use crate::telemetry::aggregator::TelemetryAggregator;
use crate::telemetry::mqtt_client::{BrokerRuntimeConfig, OutboundMqttCommand, run_mqtt_session};
use crate::telemetry::types::TopicPrefix;
use crate::telemetry::workers::WorkerPool;
use parking_lot::{Mutex, RwLock};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

pub struct MqttSupervisor {
    swap_tx: mpsc::Sender<Option<BrokerRuntimeConfig>>,
    swap_rx: Mutex<Option<mpsc::Receiver<Option<BrokerRuntimeConfig>>>>,
    cmd_forward_tx: Arc<RwLock<Option<mpsc::Sender<OutboundMqttCommand>>>>,
    active_config: Arc<RwLock<Option<BrokerRuntimeConfig>>>,
    pool: Arc<WorkerPool>,
    allowed_prefixes: Arc<RwLock<Vec<TopicPrefix>>>,
    aggregator: Arc<TelemetryAggregator>,
}

impl MqttSupervisor {
    pub fn new(
        pool: Arc<WorkerPool>,
        allowed_prefixes: Arc<RwLock<Vec<TopicPrefix>>>,
        aggregator: Arc<TelemetryAggregator>,
    ) -> Arc<Self> {
        let (swap_tx, swap_rx) = mpsc::channel::<Option<BrokerRuntimeConfig>>(8);
        let cmd_forward_tx: Arc<RwLock<Option<mpsc::Sender<OutboundMqttCommand>>>> =
            Arc::new(RwLock::new(None));
        let active_config: Arc<RwLock<Option<BrokerRuntimeConfig>>> = Arc::new(RwLock::new(None));

        Arc::new(Self {
            swap_tx,
            swap_rx: Mutex::new(Some(swap_rx)),
            cmd_forward_tx,
            active_config,
            pool,
            allowed_prefixes,
            aggregator,
        })
    }

    pub fn start(&self) {
        let Some(mut swap_rx) = self.swap_rx.lock().take() else {
            return;
        };

        let cmd_ref = Arc::clone(&self.cmd_forward_tx);
        let cfg_ref = Arc::clone(&self.active_config);
        let pool = Arc::clone(&self.pool);
        let allowed_prefixes = Arc::clone(&self.allowed_prefixes);
        let aggregator = Arc::clone(&self.aggregator);

        tokio::spawn(async move {
            let mut active_task: Option<(watch::Sender<bool>, JoinHandle<()>)> = None;

            while let Some(next_cfg) = swap_rx.recv().await {
                if let Some((stop_tx, handle)) = active_task.take() {
                    let _ = stop_tx.send(true);
                    *cmd_ref.write() = None;
                    let _ = handle.await;
                }

                *cfg_ref.write() = next_cfg.clone();

                let Some(cfg) = next_cfg else {
                    aggregator.set_broker_status(false, "Disconnected");
                    continue;
                };

                *allowed_prefixes.write() = cfg.prefixes.clone();
                let (cmd_tx, cmd_rx) = mpsc::channel::<OutboundMqttCommand>(128);
                let (stop_tx, stop_rx) = watch::channel(false);
                *cmd_ref.write() = Some(cmd_tx);

                let pool_c = Arc::clone(&pool);
                let agg_c = Arc::clone(&aggregator);
                let handle = tokio::spawn(async move {
                    run_mqtt_session(cfg, pool_c, agg_c, cmd_rx, stop_rx).await;
                });
                active_task = Some((stop_tx, handle));
            }
        });
    }

    pub async fn activate(&self, cfg: Option<BrokerRuntimeConfig>) {
        let _ = self.swap_tx.send(cfg).await;
    }

    pub async fn send_command(&self, cmd: OutboundMqttCommand) -> Result<(), &'static str> {
        let tx = self.cmd_forward_tx.read().clone();
        let Some(sender) = tx else {
            return Err("no active mqtt broker connection");
        };
        sender
            .send(cmd)
            .await
            .map_err(|_| "mqtt command channel closed")
    }

    pub fn current_prefixes_label(&self) -> String {
        let guard = self.active_config.read();
        match guard.as_ref() {
            Some(cfg) => cfg
                .prefixes
                .iter()
                .map(|p| format!("{}/+", p.as_str()))
                .collect::<Vec<_>>()
                .join(", "),
            None => String::from("-"),
        }
    }
}
