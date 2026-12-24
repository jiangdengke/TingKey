//! Carbon Text Input Source Services are main-thread only.
use super::cf::{CFEqual, NIL, Owned, Ref};
use objc2_foundation::{MainThreadMarker, NSBundle, NSString, ns_string};
use std::{ffi::c_char, path::PathBuf};
use tingkey::voice::{Source, Target, choose};

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn TISCreateInputSourceList(properties: Ref, include_disabled: u8) -> Ref;
    fn TISCopyCurrentKeyboardInputSource() -> Ref;
    fn TISGetInputSourceProperty(source: Ref, key: Ref) -> Ref;
    fn TISSelectInputSource(source: Ref) -> i32;
    static kTISPropertyInputSourceID: Ref;
    static kTISPropertyLocalizedName: Ref;
    static kTISPropertyBundleID: Ref;
    static kTISPropertyInputSourceIsSelectCapable: Ref;
    static kTISPropertyInputSourceIsEnabled: Ref;
    static kTISPropertyInputSourceCategory: Ref;
    static kTISCategoryKeyboardInputSource: Ref;
    static kTISNotifySelectedKeyboardInputSourceChanged: Ref;
    static kTISNotifyEnabledKeyboardInputSourcesChanged: Ref;
}
type Notify = extern "C" fn(Ref, Ref, Ref, Ref, Ref);
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    fn CFStringGetLength(string: Ref) -> isize;
    fn CFStringGetCString(string: Ref, buffer: *mut c_char, capacity: isize, encoding: u32) -> u8;
    static kCFBooleanTrue: Ref;
    fn CFNotificationCenterGetDistributedCenter() -> Ref;
    fn CFNotificationCenterAddObserver(
        center: Ref,
        observer: Ref,
        callback: Notify,
        name: Ref,
        object: Ref,
        behavior: isize,
    );
    fn CFNotificationCenterRemoveEveryObserver(center: Ref, observer: Ref);
}

fn string(source: Ref, key: Ref) -> Option<String> {
    // Only called with CFString properties and a live source.
    unsafe {
        let s = TISGetInputSourceProperty(source, key);
        if s.is_null() {
            return None;
        }
        let cap = CFStringGetLength(s).checked_mul(4)?.checked_add(1)?;
        let mut buf = vec![0; cap as usize];
        if CFStringGetCString(s, buf.as_mut_ptr().cast(), cap, 0x08000100) == 0 {
            return None;
        }
        buf.truncate(buf.iter().position(|b| *b == 0)?);
        String::from_utf8(buf).ok()
    }
}

fn property_is(source: Ref, key: Ref, value: Ref) -> bool {
    unsafe {
        let prop = TISGetInputSourceProperty(source, key);
        !prop.is_null() && CFEqual(prop, value) != 0
    }
}

pub struct Inputs {
    _main: MainThreadMarker,
    home: PathBuf,
}
impl Inputs {
    pub fn new(mtm: MainThreadMarker, home: PathBuf) -> Self {
        Self { _main: mtm, home }
    }
    pub fn current(&self) -> Option<String> {
        unsafe {
            let source = Owned::take(TISCopyCurrentKeyboardInputSource())?;
            string(source.raw(), kTISPropertyInputSourceID)
        }
    }

    // Borrowed elements never escape the backing array.
    fn visit(&self, all: bool, mut visit: impl FnMut(Ref, String) -> bool) {
        unsafe {
            let Some(array) = Owned::take(TISCreateInputSourceList(NIL, all.into())) else {
                return;
            };
            for i in 0..CFArrayGetCount(array.raw()) {
                let s = CFArrayGetValueAtIndex(array.raw(), i);
                if s.is_null()
                    || !property_is(
                        s,
                        kTISPropertyInputSourceCategory,
                        kTISCategoryKeyboardInputSource,
                    )
                {
                    continue;
                }
                if !all
                    && (!property_is(s, kTISPropertyInputSourceIsSelectCapable, kCFBooleanTrue)
                        || !property_is(s, kTISPropertyInputSourceIsEnabled, kCFBooleanTrue))
                {
                    continue;
                }
                if let Some(id) = string(s, kTISPropertyInputSourceID)
                    && visit(s, id)
                {
                    break;
                }
            }
        }
    }

    pub fn list(&self, all: bool) -> Vec<Source> {
        let mut items = Vec::new();
        self.visit(all, |s, id| {
            items.push(Source {
                id,
                name: unsafe { string(s, kTISPropertyLocalizedName) }.unwrap_or_default(),
                bundle: unsafe { string(s, kTISPropertyBundleID) }.unwrap_or_default(),
            });
            false
        });
        items
    }
    pub fn select(&self, required: &str) -> bool {
        let mut ok = false;
        self.visit(false, |s, id| {
            if id != required {
                return false;
            }
            let code = unsafe { TISSelectInputSource(s) };
            ok = code == 0;
            if !ok {
                tracing::warn!(code, "TIS selection failed");
            }
            true
        });
        ok
    }
    pub fn version(&self) -> Option<String> {
        let path = "Library/Input Methods/DoubaoIme.app";
        [PathBuf::from("/").join(path), self.home.join(path)]
            .into_iter()
            .find_map(|p| {
                let b = NSBundle::bundleWithPath(&NSString::from_str(p.to_str()?))?;
                let version =
                    b.objectForInfoDictionaryKey(ns_string!("CFBundleShortVersionString"))?;
                Some(version.downcast::<NSString>().ok()?.to_string())
            })
    }
    pub fn target(&self, current: &str, requested: &str) -> Result<Target, &'static str> {
        let items = self.list(false);
        let Some(s) = choose(&items, requested, current) else {
            return Err(if requested.is_empty() {
                "未找到已启用的豆包输入法"
            } else {
                "指定的豆包输入源不可用"
            });
        };
        Ok(Target {
            id: s.id.clone(),
            version: self.version(),
        })
    }
    pub fn diagnosis(&self, cfg: &tingkey::config::Config) -> String {
        let sources = self.list(false);
        let modes = sources
            .iter()
            .filter(|s| s.doubao())
            .map(|s| format!("{} · {}", s.name, s.id))
            .collect::<Vec<_>>();
        let version = self.version();
        if modes.is_empty() {
            if version.is_some() || self.list(true).iter().any(Source::doubao) {
                return "已找到豆包，但没有可选的输入源。请在系统设置 → 键盘 → 输入法中添加并启用豆包。".into();
            }
            return "未检测到豆包输入法。请先安装 macOS 版，并在系统设置 → 键盘 → 输入法中添加豆包。".into();
        }
        let current = self.current().unwrap_or_default();
        let selected =
            choose(&sources, &cfg.input_source_id, &current).map_or("指定的 ID 不可用", |s| &s.id);
        let strategy = cfg
            .voice_strategy
            .resolve(version.as_deref(), cfg.activation);
        format!(
            "版本 {} · {strategy:?}\n目标 {selected}\n\n可用输入源\n{}\n\n请核对豆包语音键是否为 {}。",
            version.as_deref().unwrap_or("未知"),
            modes.join("\n"),
            cfg.voice_hotkey
        )
    }
}

pub struct Observer(Box<u8>);
impl Observer {
    pub fn new(_mtm: MainThreadMarker) -> Self {
        extern "C" fn changed(_: Ref, _: Ref, name: Ref, _: Ref, _: Ref) {
            if !name.is_null() {
                let enabled =
                    unsafe { CFEqual(name, kTISNotifyEnabledKeyboardInputSourcesChanged) != 0 };
                crate::app::source_changed(enabled);
            }
        }
        let mut token = Box::new(0);
        // Unique stable address, never dereferenced by the notification center.
        unsafe {
            for name in [
                kTISNotifySelectedKeyboardInputSourceChanged,
                kTISNotifyEnabledKeyboardInputSourcesChanged,
            ] {
                CFNotificationCenterAddObserver(
                    CFNotificationCenterGetDistributedCenter(),
                    (&raw mut *token).cast(),
                    changed,
                    name,
                    NIL,
                    4,
                );
            }
        }
        Self(token)
    }
}
impl Drop for Observer {
    fn drop(&mut self) {
        unsafe {
            CFNotificationCenterRemoveEveryObserver(
                CFNotificationCenterGetDistributedCenter(),
                (&raw mut *self.0).cast(),
            );
        }
    }
}
