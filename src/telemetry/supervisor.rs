use crate::telemetry::aggregator::TelemetryAggregator;
use crate::telemetry::mqtt_client::{BrokerRuntimeConfig, OutboundMqttCommand, run_mqtt_session};
use crate::telemetry::types::TopicPrefix;
use crate::telemetry::workers::WorkerPool;
use parking_lot::{Mutex, RwLock};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant};

const IDLE_STATUS_LABEL: &str = "Idle (No Web Clients)";

enum SupervisorEvent {
    SetConfig(Option<Box<BrokerRuntimeConfig>>),
    SetWebClients(bool),
}

enum LoopWake {
    Event(Option<SupervisorEvent>),
    IdleExpired,
}

pub struct MqttSupervisor {
    event_tx: mpsc::Sender<SupervisorEvent>,
    event_rx: Mutex<Option<mpsc::Receiver<SupervisorEvent>>>,
    cmd_forward_tx: Arc<RwLock<Option<mpsc::Sender<OutboundMqttCommand>>>>,
    active_config: Arc<RwLock<Option<BrokerRuntimeConfig>>>,
    pool: Arc<WorkerPool>,
    allowed_prefixes: Arc<RwLock<Vec<TopicPrefix>>>,
    aggregator: Arc<TelemetryAggregator>,
    on_demand: bool,
    idle_disconnect: Duration,
    idle_standby: Arc<AtomicBool>,
}

impl MqttSupervisor {
    pub fn new(
        pool: Arc<WorkerPool>,
        allowed_prefixes: Arc<RwLock<Vec<TopicPrefix>>>,
        aggregator: Arc<TelemetryAggregator>,
        on_demand: bool,
        idle_disconnect: Duration,
    ) -> Arc<Self> {
        let (event_tx, event_rx) = mpsc::channel::<SupervisorEvent>(32);
        let cmd_forward_tx: Arc<RwLock<Option<mpsc::Sender<OutboundMqttCommand>>>> =
            Arc::new(RwLock::new(None));
        let active_config: Arc<RwLock<Option<BrokerRuntimeConfig>>> = Arc::new(RwLock::new(None));

        Arc::new(Self {
            event_tx,
            event_rx: Mutex::new(Some(event_rx)),
            cmd_forward_tx,
            active_config,
            pool,
            allowed_prefixes,
            aggregator,
            on_demand,
            idle_disconnect,
            idle_standby: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn start(&self) {
        let Some(mut event_rx) = self.event_rx.lock().take() else {
            return;
        };

        let cmd_ref = Arc::clone(&self.cmd_forward_tx);
        let cfg_ref = Arc::clone(&self.active_config);
        let pool = Arc::clone(&self.pool);
        let allowed_prefixes = Arc::clone(&self.allowed_prefixes);
        let aggregator = Arc::clone(&self.aggregator);
        let on_demand = self.on_demand;
        let idle_disconnect = self.idle_disconnect;
        let idle_standby = Arc::clone(&self.idle_standby);

        tokio::spawn(async move {
            let mut desired_config: Option<BrokerRuntimeConfig> = None;
            let mut active_task: Option<(watch::Sender<bool>, JoinHandle<()>)> = None;
            let mut has_clients = false;
            let mut idle_deadline: Option<Instant> = None;

            loop {
                let wake = if let Some(deadline) = idle_deadline {
                    tokio::select! {
                        ev = event_rx.recv() => LoopWake::Event(ev),
                        _ = tokio::time::sleep_until(deadline) => LoopWake::IdleExpired,
                    }
                } else {
                    LoopWake::Event(event_rx.recv().await)
                };

                match wake {
                    LoopWake::Event(None) => {
                        stop_active_session(&mut active_task, &cmd_ref).await;
                        break;
                    }
                    LoopWake::Event(Some(SupervisorEvent::SetConfig(next_cfg))) => {
                        let next_cfg = next_cfg.map(|b| *b);
                        desired_config = next_cfg.clone();
                        *cfg_ref.write() = next_cfg.clone();

                        let Some(cfg) = next_cfg else {
                            idle_deadline = None;
                            stop_active_session(&mut active_task, &cmd_ref).await;
                            idle_standby.store(false, Ordering::Relaxed);
                            aggregator.set_broker_status(false, "Disconnected");
                            continue;
                        };

                        *allowed_prefixes.write() = cfg.prefixes.clone();
                        if !on_demand || has_clients || active_task.is_some() {
                            stop_active_session(&mut active_task, &cmd_ref).await;
                            active_task = Some(spawn_session(cfg, &cmd_ref, &pool, &aggregator));
                            idle_standby.store(false, Ordering::Relaxed);
                        } else {
                            idle_standby.store(true, Ordering::Relaxed);
                            aggregator.set_broker_status(false, IDLE_STATUS_LABEL);
                        }
                    }
                    LoopWake::Event(Some(SupervisorEvent::SetWebClients(now_has_clients))) => {
                        has_clients = now_has_clients;
                        if has_clients {
                            idle_deadline = None;
                            if active_task.is_none()
                                && let Some(cfg) = desired_config.clone()
                            {
                                active_task =
                                    Some(spawn_session(cfg, &cmd_ref, &pool, &aggregator));
                                idle_standby.store(false, Ordering::Relaxed);
                            }
                        } else if on_demand && active_task.is_some() {
                            idle_deadline = Some(Instant::now() + idle_disconnect);
                        }
                    }
                    LoopWake::IdleExpired => {
                        idle_deadline = None;
                        if on_demand && !has_clients {
                            stop_active_session(&mut active_task, &cmd_ref).await;
                            idle_standby.store(true, Ordering::Relaxed);
                            aggregator.set_broker_status(false, IDLE_STATUS_LABEL);
                        }
                    }
                }
            }
        });
    }

    pub async fn activate(&self, cfg: Option<BrokerRuntimeConfig>) {
        let _ = self
            .event_tx
            .send(SupervisorEvent::SetConfig(cfg.map(Box::new)))
            .await;
    }

    pub fn notify_web_clients(&self, has_clients: bool) {
        let _ = self
            .event_tx
            .try_send(SupervisorEvent::SetWebClients(has_clients));
    }

    pub fn is_idle_standby(&self) -> bool {
        self.idle_standby.load(Ordering::Relaxed)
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

async fn stop_active_session(
    active_task: &mut Option<(watch::Sender<bool>, JoinHandle<()>)>,
    cmd_ref: &Arc<RwLock<Option<mpsc::Sender<OutboundMqttCommand>>>>,
) {
    if let Some((stop_tx, handle)) = active_task.take() {
        let _ = stop_tx.send(true);
        *cmd_ref.write() = None;
        let _ = handle.await;
    }
}

fn spawn_session(
    cfg: BrokerRuntimeConfig,
    cmd_ref: &Arc<RwLock<Option<mpsc::Sender<OutboundMqttCommand>>>>,
    pool: &Arc<WorkerPool>,
    aggregator: &Arc<TelemetryAggregator>,
) -> (watch::Sender<bool>, JoinHandle<()>) {
    let (cmd_tx, cmd_rx) = mpsc::channel::<OutboundMqttCommand>(128);
    let (stop_tx, stop_rx) = watch::channel(false);
    *cmd_ref.write() = Some(cmd_tx);

    let pool_c = Arc::clone(pool);
    let agg_c = Arc::clone(aggregator);
    let handle = tokio::spawn(async move {
        run_mqtt_session(cfg, pool_c, agg_c, cmd_rx, stop_rx).await;
    });
    (stop_tx, handle)
}
