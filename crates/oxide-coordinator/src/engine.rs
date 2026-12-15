//! Coordinator engine with embedded MQTT broker and Actix Web server

use crate::{
    auth::AuthService,
    config::CoordinatorConfig,
    error::{CoordinatorError, Result},
    handlers,
    storage::Storage,
};
use actix_web::dev::ServerHandle;
use actix_web::{App, HttpServer, middleware, web};
use actix_web_prometheus::PrometheusMetricsBuilder;
use mqtt_broker::{Broker, BrokerServer};
use oxide_core::MeshName;
use oxide_crypto::DeviceIdentityKey;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use tokio::sync::mpsc;
use tracing::{error, info};

/// Main coordinator instance
pub struct Coordinator {
    config: CoordinatorConfig,
    http_handle: Option<ServerHandle>,
    auth_service: Arc<AuthService>,
    storage: Arc<Storage>,
    signing_key: Arc<DeviceIdentityKey>,
    ipam_next_host: Arc<AtomicU32>,
    shutdown_tx: Option<mpsc::Sender<()>>,
}

impl Coordinator {
    /// Create a new coordinator
    pub async fn new(config: CoordinatorConfig) -> Result<Self> {
        let auth_service = Arc::new(AuthService::new(&config.auth)?);
        let storage = Arc::new(Storage::new_async(&config.storage).await?);

        Ok(Self {
            config,
            http_handle: None,
            auth_service,
            storage,
            signing_key: Arc::new(DeviceIdentityKey::generate()),
            ipam_next_host: Arc::new(AtomicU32::new(2)), // 100.64.0.2+
            shutdown_tx: None,
        })
    }

    /// Start the coordinator
    pub async fn start(&mut self) -> Result<()> {
        info!(
            "Starting oxide-coordinator for mesh: {}",
            self.config.mesh_name
        );

        // Start MQTT broker
        self.start_mqtt_broker().await?;

        // Start Actix Web HTTP server
        self.start_http_server().await?;

        info!("Coordinator started successfully");
        Ok(())
    }

    /// Start MQTT broker (`mqtt-broker` with JWT/topic ACL enforcement)
    async fn start_mqtt_broker(&mut self) -> Result<()> {
        let broker = Arc::new(Broker::with_auth(None, self.auth_service.clone()));
        let server = BrokerServer::new(broker);

        for listener in &self.config.mqtt_listeners {
            let bind_addr = listener.bind;
            if let Err(e) = server.listen_tcp(bind_addr).await {
                error!("MQTT broker TCP bind failed on {}: {:?}", bind_addr, e);
                return Err(CoordinatorError::Internal(format!(
                    "MQTT bind failed on {}: {}",
                    bind_addr, e
                )));
            }
        }

        info!(
            "MQTT broker started on {} listeners",
            self.config.mqtt_listeners.len()
        );
        Ok(())
    }

    /// Start Actix Web HTTP server
    async fn start_http_server(&mut self) -> Result<()> {
        let http_config = self.config.http.clone();
        let auth_service = self.auth_service.clone();
        let storage = self.storage.clone();
        let signing_key = self.signing_key.clone();
        let ipam_next_host = self.ipam_next_host.clone();
        let mesh_name = MeshName::new(&self.config.mesh_name)
            .map_err(|e| CoordinatorError::Internal(e.to_string()))?;

        let prometheus = PrometheusMetricsBuilder::new("oxide_coordinator")
            .endpoint("/metrics")
            .build()
            .map_err(|e| CoordinatorError::Internal(e.to_string()))?;

        let relay_broker = Arc::new(handlers::tunnel_ws::RelayBroker::default());

        let server = HttpServer::new(move || {
            let cors = if http_config.cors {
                actix_cors::Cors::default()
                    .allow_any_origin()
                    .allow_any_method()
                    .allow_any_header()
                    .max_age(3600)
            } else {
                actix_cors::Cors::default()
            };

            let app_state = AppState {
                auth: auth_service.clone(),
                storage: storage.clone(),
                mesh_name: mesh_name.clone(),
                signing_key: signing_key.clone(),
                ipam_next_host: ipam_next_host.clone(),
            };

            App::new()
                .wrap(middleware::Logger::default())
                .wrap(middleware::Compress::default())
                .wrap(prometheus.clone())
                .wrap(cors)
                .app_data(web::Data::new(app_state))
                .app_data(web::Data::new(prometheus.clone()))
                .app_data(web::Data::new(auth_service.clone()))
                .app_data(web::Data::new(storage.clone()))
                .app_data(web::Data::new(mesh_name.clone()))
                .app_data(web::Data::new(relay_broker.clone()))
                .service(web::scope("/api/v1").configure(handlers::configure_routes))
                .service(
                    web::scope("/health")
                        .route("", web::get().to(handlers::health::health_check))
                        .route("/ready", web::get().to(handlers::health::readiness_check))
                        .route("/live", web::get().to(handlers::health::liveness_check)),
                )
                .service(
                    web::scope("/metrics")
                        .route("", web::get().to(handlers::metrics::metrics_endpoint)),
                )
                // Serve static files (Dioxus WASM)
                .service(
                    actix_files::Files::new(
                        "/",
                        http_config
                            .static_dir
                            .clone()
                            .unwrap_or_else(|| "./static".into()),
                    )
                    .index_file("index.html")
                    .prefer_utf8(true),
                )
        })
        .bind(http_config.bind)?
        .workers(http_config.workers)
        .run();

        let handle = server.handle();
        tokio::spawn(server);

        self.http_handle = Some(handle);
        info!("HTTP server started on {}", http_config.bind);
        Ok(())
    }

    /// Stop the coordinator
    pub async fn stop(&mut self) -> Result<()> {
        info!("Stopping coordinator...");

        if let Some(handle) = self.http_handle.take() {
            handle.stop(true).await;
        }

        info!("Coordinator stopped");
        Ok(())
    }

    /// Wait for shutdown signal
    pub async fn wait_for_shutdown(&mut self) {
        let (tx, mut rx) = mpsc::channel(1);
        self.shutdown_tx = Some(tx);
        rx.recv().await;
    }
}

/// Shared application state
#[derive(Clone)]
pub struct AppState {
    pub auth: Arc<AuthService>,
    pub storage: Arc<Storage>,
    pub mesh_name: MeshName,
    pub signing_key: Arc<DeviceIdentityKey>,
    pub ipam_next_host: Arc<AtomicU32>,
}

impl AppState {
    /// Allocate a unique overlay IPv4 address from the `100.64.0.0/10` CGNAT pool.
    pub fn allocate_overlay_ipv4(&self) -> Ipv4Addr {
        let offset = self.ipam_next_host.fetch_add(1, Ordering::Relaxed);
        let base: u32 = u32::from(Ipv4Addr::new(100, 64, 0, 0));
        let host_mask: u32 = (1 << 22) - 1;
        let ip_u32 = base | ((offset & host_mask).max(2));
        Ipv4Addr::from(ip_u32)
    }
}
