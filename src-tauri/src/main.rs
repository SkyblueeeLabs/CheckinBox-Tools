// Windows release 构建时不弹控制台窗口
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use checkinbox_lib::commands;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--selftest") {
        checkinbox_lib::selftest::run();
        return;
    }

    // 把本机客户端登录态的账号全部导入（MiniMax / 妙手）
    if args.iter().any(|a| a == "--import-local") {
        println!("=== 导入本机客户端登录态 ===");
        match commands::cli_import_local() {
            Ok(()) => println!("=== 完成 ==="),
            Err(e) => {
                eprintln!("失败：{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    // 命令行版设备授权：发起会话并落盘，轮询交给应用
    if let Some(pos) = args.iter().position(|a| a == "--device-auth") {
        let provider = args
            .get(pos + 1)
            .cloned()
            .unwrap_or_else(|| "qoder".to_string());
        if let Err(e) = commands::cli_device_auth(&provider) {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }

    // 命令行导入迁移包（换机）：--import-accounts <file> [--password <pw>]
    //                                        [--overwrite] [--platform <provider>]
    if let Some(pos) = args.iter().position(|a| a == "--import-accounts") {
        let path = args.get(pos + 1).cloned().unwrap_or_default();
        if path.is_empty() {
            eprintln!("用法：--import-accounts <文件> [--password <口令>] [--overwrite] [--platform <provider>]");
            std::process::exit(1);
        }
        let password = args
            .iter()
            .position(|a| a == "--password")
            .and_then(|i| args.get(i + 1))
            .cloned()
            .or_else(|| std::env::var("CHECKINBOX_TRANSFER_PASSWORD").ok())
            .filter(|p| !p.is_empty());
        let overwrite = args.iter().any(|a| a == "--overwrite");
        let platform = args
            .iter()
            .position(|a| a == "--platform")
            .and_then(|i| args.get(i + 1))
            .cloned();
        if let Err(e) =
            commands::cli_import_accounts(&path, password.as_deref(), overwrite, platform.as_deref())
        {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }

    // 命令行诊断：把平台 / 加密后端 / 客户端定位与进程状态写进文件
    // 环境变量通道：从 Finder / `open -a` 起动的实例拿不到命令行参数，
    // 排障时用 `launchctl setenv CHECKINBOX_DIAGNOSE 1` 也能触发同一份报告
    if args.iter().any(|a| a == "--diagnose")
        || std::env::var_os("CHECKINBOX_DIAGNOSE").is_some()
    {
        if let Err(e) = commands::cli_diagnose() {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }

    // 命令行打开 / 关闭客户端
    if let Some(pos) = args.iter().position(|a| a == "--open-client") {
        let provider = args.get(pos + 1).cloned().unwrap_or_default();
        if provider.is_empty() {
            eprintln!("用法：--open-client <provider>");
            std::process::exit(1);
        }
        if let Err(e) = commands::cli_open_client(&provider) {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--close-client") {
        let provider = args.get(pos + 1).cloned().unwrap_or_default();
        if provider.is_empty() {
            eprintln!("用法：--close-client <provider>");
            std::process::exit(1);
        }
        if let Err(e) = commands::cli_close_client(&provider) {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }

    // 命令行只读探测账号池：查签到状态与额度，不领取
    if args.iter().any(|a| a == "--check-accounts") {
        if let Err(e) = commands::cli_check_accounts() {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }

    // 命令行列出账号池：核对导入结果
    if args.iter().any(|a| a == "--list-accounts") {
        if let Err(e) = commands::cli_list_accounts() {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }

    // 命令行版切换客户端账号（会备份原登录态并启动客户端）
    if let Some(pos) = args.iter().position(|a| a == "--switch-client") {
        let provider = args.get(pos + 1).cloned().unwrap_or_default();
        let account = args.get(pos + 2).cloned().unwrap_or_default();
        if provider.is_empty() || account.is_empty() {
            eprintln!("用法：--switch-client <minimax|qoder|miaoshou> <account_id>");
            std::process::exit(1);
        }
        // CLI 路径要跑 async 的捕获/保活（MiniMax 需要 token 实测与刷新）
        let switched = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
            .and_then(|rt| rt.block_on(commands::cli_switch_client(&provider, &account)));
        if let Err(e) = switched {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }

    // 列出客户端登录态的多代备份
    if let Some(pos) = args.iter().position(|a| a == "--list-client-backups") {
        let provider = args.get(pos + 1).cloned().unwrap_or_default();
        if provider.is_empty() {
            eprintln!("用法：--list-client-backups <minimax|miaoshou|qoder>");
            std::process::exit(1);
        }
        if let Err(e) = commands::cli_list_client_backups(&provider) {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }

    // 回滚到指定的一代客户端登录态备份
    if let Some(pos) = args.iter().position(|a| a == "--restore-client-backup") {
        let provider = args.get(pos + 1).cloned().unwrap_or_default();
        let op_id = args.get(pos + 2).cloned().unwrap_or_default();
        if provider.is_empty() || op_id.is_empty() {
            eprintln!("用法：--restore-client-backup <minimax|miaoshou|qoder> <操作id>");
            std::process::exit(1);
        }
        if let Err(e) = commands::cli_restore_client_backup(&provider, &op_id) {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }

    // 给某个 Trae 账号重新分配签到设备号（撞号报 9095 / 设备号被拒报 9074 时用）
    if let Some(pos) = args.iter().position(|a| a == "--reassign-checkin-device") {
        let provider = args.get(pos + 1).cloned().unwrap_or_default();
        let account = args.get(pos + 2).cloned().unwrap_or_default();
        if provider.is_empty() || account.is_empty() {
            eprintln!("用法：--reassign-checkin-device <provider> <account_id>");
            std::process::exit(1);
        }
        if let Err(e) = commands::cli_reassign_checkin_device(&provider, &account) {
            eprintln!("失败：{e}");
            std::process::exit(1);
        }
        return;
    }

    checkinbox_lib::run()
}
