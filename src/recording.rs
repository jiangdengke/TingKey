//! PCM retained by one dictation session. The microphone callback cannot
//! block, so keep draining its queue even while the network is stalled.
use tokio::{
    sync::mpsc::Receiver,
    time::{Duration, sleep},
};

// 16 kHz mono s16le, five minutes plus one second of scheduling slack.
const LIMIT: usize = 32_000 * 301;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureError {
    NoSpeech,
    Overrun,
}

#[derive(Default)]
pub(crate) struct Audio {
    pub data: Vec<u8>,
    pub done: bool,
}

/// A live recording has no retry count limit. Once EOF arrives, give
/// final delivery its own retry budget under the UI's 45-second deadline.
pub(crate) async fn recognize<T, E: From<CaptureError> + Copy>(
    mut rx: Receiver<Vec<u8>>,
    retryable: impl Fn(E) -> bool,
    mut attempt: impl AsyncFnMut(&mut Audio, &mut Receiver<Vec<u8>>) -> Result<T, E>,
) -> Result<T, E> {
    let mut audio = Audio::default();
    let mut live_delay = 1;
    let mut final_delays = [1, 2, 4].into_iter();
    loop {
        let error = match attempt(&mut audio, &mut rx).await {
            Err(error) if retryable(error) => error,
            answer => return answer,
        };
        if audio.done {
            let Some(delay) = final_delays.next() else {
                return Err(error);
            };
            tracing::debug!(retry_delay_s = delay, "ASR final reconnect");
            sleep(Duration::from_secs(delay)).await;
        } else {
            tracing::debug!(retry_delay_s = live_delay, "ASR live reconnect");
            let wait = sleep(Duration::from_secs(live_delay));
            tokio::pin!(wait);
            // Release interrupts the live backoff. Do not delay final delivery
            // or restart the timer for each microphone callback.
            while !audio.done {
                tokio::select! {
                    _ = &mut wait => break,
                    packet = audio.next(&mut rx) => packet?,
                }
            }
            live_delay = (live_delay * 2).min(8);
        }
    }
}

impl Audio {
    pub async fn next(&mut self, rx: &mut Receiver<Vec<u8>>) -> Result<(), CaptureError> {
        match rx.recv().await {
            Some(pcm) if pcm.len() <= LIMIT - self.data.len() => self.data.extend(pcm),
            Some(_) => return Err(CaptureError::Overrun),
            None => self.done = true,
        }
        Ok(())
    }

    /// Poll the same operation throughout. A microphone packet must not
    /// restart a timeout or cancel a partially completed socket write.
    pub async fn during<F: Future>(
        &mut self,
        rx: &mut Receiver<Vec<u8>>,
        operation: F,
    ) -> Result<F::Output, CaptureError> {
        tokio::pin!(operation);
        while !self.done {
            tokio::select! {
                biased;
                result = &mut operation => return Ok(result),
                packet = self.next(rx) => packet?,
            }
        }
        Ok(operation.await)
    }

    async fn first(&mut self, rx: &mut Receiver<Vec<u8>>) -> Result<(), CaptureError> {
        while self.data.is_empty() && !self.done {
            self.next(rx).await?;
        }
        if self.data.is_empty() {
            return Err(CaptureError::NoSpeech);
        }
        Ok(())
    }

    /// Overlap dialing with capture, but never start a session without PCM.
    pub async fn prepare<S, E: From<CaptureError>>(
        &mut self,
        rx: &mut Receiver<Vec<u8>>,
        dial: impl Future<Output = Result<S, E>>,
    ) -> Result<S, E> {
        tokio::pin!(dial);
        tokio::select! {
            biased;
            ready = self.first(rx) => ready?,
            result = &mut dial => {
                let socket = result?;
                self.first(rx).await?;
                return Ok(socket);
            }
        }
        self.during(rx, dial).await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};
    use tokio::sync::{mpsc, oneshot};

    #[tokio::test(start_paused = true)]
    async fn network_recovers_while_held_after_the_old_retry_limit() {
        use crate::asr::Failure;
        let (tx, rx) = mpsc::channel(2);
        let start = tokio::time::Instant::now();
        let mut attempts = vec![];
        let request = recognize(rx, Failure::retry, async |audio, rx| {
            attempts.push(start.elapsed().as_secs());
            if attempts.len() <= 4 {
                return Err(Failure::Network);
            }
            assert!(!audio.done);
            while !audio.done {
                audio.next(rx).await?;
            }
            Ok(audio.data.clone())
        });
        let capture = async move {
            for i in 0..180 {
                tx.try_send(vec![i; 3200]).unwrap();
                sleep(Duration::from_millis(100)).await;
            }
        };
        let (result, ()) = tokio::join!(request, capture);
        assert_eq!(attempts, [0, 1, 3, 7, 15]);
        let data = result.unwrap();
        assert_eq!(data.len(), 180 * 3200);
        for (i, chunk) in data.as_chunks::<3200>().0.iter().enumerate() {
            assert!(chunk.iter().all(|&n| n == i as u8));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn release_wakes_live_backoff_and_final_retries_are_bounded() {
        use crate::wetype::Failure;
        let (tx, rx) = mpsc::channel(2);
        let start = tokio::time::Instant::now();
        let mut final_attempts = vec![];
        let request = recognize(rx, Failure::retry, async |audio, _| {
            if audio.done {
                final_attempts.push(start.elapsed().as_secs());
                assert_eq!(audio.data, [1, 2, 3, 4]);
            }
            Err::<(), _>(Failure::Network)
        });
        let capture = async move {
            tx.try_send(vec![1, 2]).unwrap();
            sleep(Duration::from_secs(16)).await;
            tx.try_send(vec![3, 4]).unwrap();
        };
        let (result, ()) = tokio::join!(request, capture);
        assert_eq!(result, Err(Failure::Network));
        assert_eq!(final_attempts, [16, 17, 19, 23]);
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_a_reconnecting_request_stops_capture_immediately() {
        use crate::wetype::Failure;
        let (tx, rx) = mpsc::channel(1);
        let mut attempts = 0;
        {
            let request = recognize(rx, Failure::retry, async |_, _| {
                attempts += 1;
                Err::<(), _>(Failure::Network)
            });
            tokio::select! {
                _ = request => panic!("must still be listening"),
                _ = sleep(Duration::from_secs(10)) => {}
            }
        }
        assert!(tx.is_closed());
        assert_eq!(attempts, 4);
    }

    #[tokio::test(start_paused = true)]
    async fn fatal_error_stops_without_waiting_for_release() {
        use crate::asr::Failure;
        let (tx, rx) = mpsc::channel(2);
        let result = recognize(rx, Failure::retry, async |_, _| Err::<(), _>(Failure::Auth)).await;
        assert_eq!(result, Err(Failure::Auth));
        assert!(tx.is_closed());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn slow_dial_drains_more_than_one_full_microphone_queue() {
        let (tx, mut rx) = mpsc::channel(512);
        let (connected, wait) = oneshot::channel();
        let mut audio = Audio::default();
        let dial = async {
            wait.await.unwrap();
            Ok::<_, CaptureError>(())
        };
        // Simulate a minute of callbacks while the connection is pending.
        // try_send matches AudioQueue: a full queue is a recording failure.
        let capture = async move {
            for n in 0..600 {
                tx.try_send(vec![n as u8; 3200]).unwrap();
                tokio::task::yield_now().await;
            }
            drop(tx);
            tokio::task::yield_now().await;
            connected.send(()).unwrap();
        };
        let (result, ()) = tokio::join!(biased; audio.prepare(&mut rx, dial), capture);
        result.unwrap();
        assert!(audio.done);
        assert_eq!(audio.data.len(), 600 * 3200);
        for (i, chunk) in audio.data.as_chunks::<3200>().0.iter().enumerate() {
            assert!(chunk.iter().all(|&byte| byte == i as u8));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn interrupted_wait_keeps_captured_audio_and_accepts_the_tail() {
        let (tx, mut rx) = mpsc::channel(2);
        let mut audio = Audio::default();
        tx.try_send(vec![1, 2]).unwrap();
        tokio::select! {
            biased;
            _ = audio.during(&mut rx, pending::<()>()) => panic!("operation must still be pending"),
            _ = ready(()) => {}
        }
        assert_eq!(audio.data, [1, 2]);
        assert!(!audio.done);
        tx.try_send(vec![3, 4]).unwrap();
        drop(tx);
        tokio::select! {
            biased;
            _ = audio.during(&mut rx, pending::<()>()) => panic!("EOF must not cancel a pending operation"),
            _ = ready(()) => {}
        }
        assert!(audio.done);
        assert_eq!(audio.data, [1, 2, 3, 4]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn waiting_does_not_grow_the_replay_buffer_past_its_limit() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut audio = Audio {
            data: vec![0; LIMIT],
            done: false,
        };
        tx.try_send(vec![0, 0]).unwrap();
        assert_eq!(
            audio.during(&mut rx, pending::<()>()).await,
            Err(CaptureError::Overrun)
        );
        assert_eq!(audio.data.len(), LIMIT);
    }
}
