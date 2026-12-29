use std::io::Write;
use std::process::ExitCode;

use deveco_server::config::ServerConfig;
use deveco_server::server;
use deveco_server::state::AppState;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn print_help() {
    println!(
        "deveco-server {VERSION}\n\nUsage:\n  deveco-server serve [options]\n\nCommands:\n  serve    Start the headless deveco server (HTTP + SSE)\n\nOptions for serve:\n  --hostname <host>   Bind hostname (default 127.0.0.1)\n  --port <port>       Bind port (default 4096)\n  --print-logs        Print request and lifecycle logs\n  -h, --help          Print help\n  -V, --version       Print version"
    );
}

fn print_serve_help() {
    println!(
        "Start the headless deveco server\n\nUsage:\n  deveco-server serve [options]\n\nOptions:\n  --hostname <host>   Bind hostname (default 127.0.0.1)\n  --port <port>       Bind port (default 4096)\n  --print-logs        Print request and lifecycle logs\n  -h, --help          Print help"
    );
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_help();
        return ExitCode::from(2);
    }
    let (command, options) = match args[0].as_str() {
        "serve" => ("serve", &args[1..]),
        "--version" | "-V" | "version" => {
            println!("{VERSION}");
            return ExitCode::SUCCESS;
        }
        "--help" | "-h" | "help" => {
            print_help();
            return ExitCode::SUCCESS;
        }
        other if other.starts_with('-') => ("serve", &args[..]),
        other => {
            eprintln!("deveco-server: 未知命令 {other}");
            print_help();
            return ExitCode::from(2);
        }
    };

    let mut hostname: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut print_logs = false;
    let mut index = 0;
    while index < options.len() {
        let arg = options[index].as_str();
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_owned())),
            None => (arg, None),
        };
        let value = |index: &mut usize| -> Option<String> {
            if let Some(value) = inline.clone() {
                return Some(value);
            }
            *index += 1;
            options.get(*index).cloned()
        };
        match flag {
            "--hostname" | "-h" => {
                if let Some(next) = value(&mut index) {
                    hostname = Some(next);
                } else {
                    eprintln!("deveco-server: --hostname 需要参数");
                    return ExitCode::from(2);
                }
            }
            "--port" | "-p" => {
                if let Some(next) = value(&mut index) {
                    match next.parse::<u16>() {
                        Ok(parsed) => port = Some(parsed),
                        Err(_) => {
                            eprintln!("deveco-server: --port 不是有效端口：{next}");
                            return ExitCode::from(2);
                        }
                    }
                } else {
                    eprintln!("deveco-server: --port 需要参数");
                    return ExitCode::from(2);
                }
            }
            "--print-logs" => print_logs = true,
            "--help" => {
                print_serve_help();
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                println!("{VERSION}");
                return ExitCode::SUCCESS;
            }
            other => {
                if print_logs {
                    eprintln!("deveco-server: 忽略未知参数 {other}");
                }
            }
        }
        index += 1;
    }

    if command != "serve" {
        print_help();
        return ExitCode::from(2);
    }
    let mut config = ServerConfig::from_env();
    if let Some(hostname) = hostname {
        config.hostname = hostname;
    }
    if let Some(port) = port {
        config.port = port;
    } else if config.port == 0 {
        config.port = 4096;
    }
    config.print_logs = print_logs;

    let state = AppState::new(config.clone());
    let warm_data_dir = config.data_dir.clone();
    std::thread::spawn(move || {
        deveco_server::dev_env::ensure_hdc_server(Some(&warm_data_dir));
    });
    let router = server::router(state);
    let address = format!("{}:{}", config.hostname, config.port);
    let listener = match tokio::net::TcpListener::bind(&address).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("deveco-server: 无法监听 {address}: {error}");
            return ExitCode::from(1);
        }
    };
    let local = listener
        .local_addr()
        .map(|addr| addr.to_string())
        .unwrap_or(address);
    println!("deveco-server {VERSION} listening on http://{local}");
    let _ = std::io::stdout().flush();
    if let Err(error) = axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
    {
        eprintln!("deveco-server: 服务异常退出：{error}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
