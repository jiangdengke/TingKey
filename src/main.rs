#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod brand;
#[cfg(target_os = "macos")]
mod feedback;
#[cfg(target_os = "macos")]
mod logging;
#[cfg(target_os = "macos")]
mod menu;
#[cfg(target_os = "macos")]
mod platform;
#[cfg(target_os = "macos")]
mod setup;

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    let mtm = objc2_foundation::MainThreadMarker::new().expect("macOS main thread");
    let args: Vec<_> = std::env::args().skip(1).collect();
    let home = std::env::home_dir().expect("home directory");
    let paths = app::Paths::new(home);
    if args.iter().any(|arg| arg == "--probe-editor") {
        let cfg = tingkey::config::Config::read(&paths.config).unwrap_or_default();
        println!("请在 5 秒内点入目标输入框。仅检查实时输入能力，不会读取文字或发键。");
        std::thread::sleep(std::time::Duration::from_secs(5));
        return objc2::rc::autoreleasepool(|_| match platform::probe_editor(&cfg) {
            Ok(None) => {
                println!("当前配置在此应用中不使用实时输入，已跳过写入能力检查。");
                std::process::ExitCode::SUCCESS
            }
            Ok(Some(method)) => {
                println!("通过实时输入预检（{method}）。实际写入效果还需验证。");
                std::process::ExitCode::SUCCESS
            }
            Err(reason) => {
                eprintln!("未通过实时输入预检（{reason}）。");
                std::process::ExitCode::FAILURE
            }
        });
    }
    if args.iter().any(|arg| arg == "--probe-tap") {
        if !platform::Permissions::check().ready() {
            eprintln!("权限尚未就绪，已跳过 CGEventTap 探测");
            return std::process::ExitCode::FAILURE;
        }
        // Do not enter the run loop. The probe cannot receive keyboard input.
        if platform::Tap::install().is_some_and(|tap| tap.live()) {
            println!("CGEventTap 创建、启用及释放成功");
            return std::process::ExitCode::SUCCESS;
        }
        eprintln!("CGEventTap 创建或启用失败");
        return std::process::ExitCode::FAILURE;
    }
    if args.iter().any(|arg| arg == "--diagnose") {
        objc2::rc::autoreleasepool(|_| {
            let cfg = tingkey::config::Config::read(&paths.config);
            println!(
                "TingKey {} · 配置 {}",
                env!("CARGO_PKG_VERSION"),
                if cfg.is_ok() {
                    "有效"
                } else {
                    "文件未生成或格式错误，以下按默认值诊断"
                }
            );
            let cfg = cfg.unwrap_or_default();
            let direct = cfg.backend.direct();
            println!("{}", platform::Permissions::check().report(direct));
            match cfg.backend {
                tingkey::config::Backend::Asr => println!(
                    "火山引擎流式识别 · {} · {:?} · {}\n无需安装豆包输入法。诊断不读取钥匙串、不录音、不联网。",
                    cfg.resource_id,
                    cfg.output,
                    if cfg.live_input && cfg.output == tingkey::config::Output::Unicode {
                        "支持时实时输入"
                    } else {
                        "识别结束后输出"
                    }
                ),
                tingkey::config::Backend::Wetype => println!(
                    "微信输入法协议直连 · {:?} · {}\n无需登录，无需安装豆包输入法。诊断不录音、不联网。",
                    cfg.output,
                    if cfg.live_input && cfg.output == tingkey::config::Output::Unicode {
                        "支持时实时输入"
                    } else {
                        "识别结束后输出"
                    }
                ),
                tingkey::config::Backend::Ime => {
                    let inputs = platform::Inputs::new(mtm, paths.home);
                    println!(
                        "当前输入源 {}\n{}",
                        inputs.current().as_deref().unwrap_or("未知"),
                        inputs.diagnosis(&cfg)
                    );
                }
            }
        });
        return std::process::ExitCode::SUCCESS;
    }
    let smoke = args.iter().any(|arg| arg == "--smoke-test");
    if let Err(e) = app::run(mtm, paths, smoke) {
        eprintln!("TingKey 启动失败：{e}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("TingKey 需要 macOS 13 或更高版本。");
}
