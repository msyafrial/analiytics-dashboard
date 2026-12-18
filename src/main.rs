#![forbid(unsafe_code)]

use app::app::configure_app;
use app::config::AppConfig;
use laravel::axum::serve::Listener;
use rustls_pemfile::{certs, private_key};
use std::fs::File;
use std::io::{self, BufReader};
use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::server::TlsStream;

struct RustlsListener {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
}

impl Listener for RustlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.tcp.accept().await {
                Ok((stream, addr)) => match self.acceptor.accept(stream).await {
                    Ok(tls_stream) => return (tls_stream, addr),
                    Err(err) => {
                        tracing::debug!(error = %err, "https handshake rejected");
                    }
                },
                Err(err) => {
                    tracing::warn!(error = %err, "tcp accept error");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

fn load_tls_acceptor(cert_path: &Path, key_path: &Path) -> Result<TlsAcceptor, String> {
    let cert_file = File::open(cert_path)
        .map_err(|e| format!("failed to open {}: {e}", cert_path.display()))?;
    let mut cert_reader = BufReader::new(cert_file);
    let cert_chain: Vec<_> = certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("invalid server TLS certificate chain: {e}"))?;

    let key_file =
        File::open(key_path).map_err(|e| format!("failed to open {}: {e}", key_path.display()))?;
    let mut key_reader = BufReader::new(key_file);
    let key = private_key(&mut key_reader)
        .map_err(|e| format!("invalid server TLS private key: {e}"))?
        .ok_or_else(|| format!("no private key found in {}", key_path.display()))?;

    let tls_cfg = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(cert_chain, key)
        .map_err(|e| format!("failed to build HTTPS ServerConfig: {e}"))?;

    Ok(TlsAcceptor::from(Arc::new(tls_cfg)))
}

fn serve_https(cfg: &AppConfig) -> ExitCode {
    let _ = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider().install_default();
    let acceptor = match load_tls_acceptor(&cfg.server_tls_cert_path, &cfg.server_tls_key_path) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("HTTPS configuration error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(err) => {
            eprintln!("tokio runtime error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let res: Result<(), String> = rt.block_on(async {
        let builder = configure_app(cfg, true).map_err(|e| e.to_string())?;
        let app = builder.try_create().map_err(|e| e.to_string())?;
        app.boot().await.map_err(|e| e.to_string())?;

        let bind_addr = format!("{}:{}", cfg.app_host, cfg.app_port);
        let tcp = TcpListener::bind(&bind_addr)
            .await
            .map_err(|e| format!("bind {bind_addr} failed: {e}"))?;
        let listener = RustlsListener { tcp, acceptor };
        let router = app.into_router();

        laravel::axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
            .map_err(|e| e.to_string())
    });

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("server error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn resolve_project_workdir() {
    if Path::new("resources/views").is_dir() {
        return;
    }
    let Ok(exe_path) = std::env::current_exe() else {
        return;
    };
    for ancestor in exe_path.ancestors().skip(1).take(5) {
        if ancestor.join("resources/views").is_dir() {
            let _ = std::env::set_current_dir(ancestor);
            break;
        }
    }
}

fn main() -> ExitCode {
    resolve_project_workdir();
    let cfg = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("configuration error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let has_cli_args = std::env::args_os().nth(1).is_some();
    if !has_cli_args && cfg.server_tls_enabled {
        return serve_https(&cfg);
    }

    match configure_app(&cfg, !has_cli_args) {
        Ok(builder) => builder.run(),
        Err(err) => {
            eprintln!("startup error: {err}");
            ExitCode::FAILURE
        }
    }
}
