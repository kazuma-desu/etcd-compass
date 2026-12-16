use etcd_client::{
    Certificate, Client, ConnectOptions, EventType, GetOptions, GetResponse, Identity,
    PermissionType, PutOptions, RoleRevokePermissionOptions, SortOrder, SortTarget, WatchOptions,
};

#[path = "auth_error.rs"]
pub mod auth_error;
use self::auth_error::AuthError;
use serde::{Deserialize, Serialize};
use std::path::Path;
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

/// Install the aws-lc-rs rustls provider as the process default so etcd TLS
/// offers hybrid X25519MLKEM768 key exchange. Must be called before any TLS
/// client is built: both the aws-lc-rs and ring provider features are enabled
/// (etcd-client forces tonic/tls-ring), so rustls cannot pick a process
/// default on its own and `ClientConfig::builder()` would panic.
/// An already-installed provider is left untouched.
pub fn install_tls_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtcdConfig {
    pub endpoint: String,
    pub username: Option<String>,
    #[serde(skip_serializing)]
    pub password: Option<String>,
    pub tls_enabled: bool,
    pub ca_cert_path: Option<String>,
    pub client_cert_path: Option<String>,
    pub client_key_path: Option<String>,
    pub skip_verify: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtcdKey {
    pub key: String,
    pub value: String,
    pub version: i64,
    pub create_revision: i64,
    pub mod_revision: i64,
    pub lease: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaseInfo {
    pub id: i64,
    pub ttl: i64,
    pub granted_ttl: i64,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchEvent {
    pub watch_id: String,
    pub event_type: String,
    pub key: String,
    pub value: Option<String>,
    pub prev_value: Option<String>,
    pub revision: i64,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterMember {
    pub id: String,
    pub name: String,
    pub peer_urls: Vec<String>,
    pub client_urls: Vec<String>,
    pub is_leader: bool,
    pub health: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterStatus {
    pub cluster_id: String,
    pub member_id: String,
    pub leader_id: String,
    pub raft_term: i64,
    pub raft_index: i64,
    pub db_size: i64,
    pub db_size_in_use: i64,
    pub version: String,
    pub members: Vec<ClusterMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthStatus {
    pub enabled: bool,
    pub auth_revision: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtcdUser {
    pub name: String,
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtcdRole {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EtcdRolePermissions {
    pub role: String,
    pub permissions: Vec<Permission>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Permission {
    pub perm_type: String,
    pub key: String,
    pub range_end: Option<String>,
}

pub struct WatchHandle {
    pub cancel_tx: mpsc::Sender<()>,
    pub task_handle: tokio::task::JoinHandle<()>,
}

pub struct EtcdClient {
    client: Client,
    config: Option<EtcdConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ErrorKind {
    Transient,
    Permanent,
    Auth,
    Authz,
}

fn get_prefix_end(key: &[u8]) -> Option<Vec<u8>> {
    for (i, v) in key.iter().enumerate().rev() {
        if *v < 0xFF {
            let mut end = Vec::from(&key[..=i]);
            end[i] = *v + 1;
            return Some(end);
        }
    }

    None
}

fn range_for_descending_prefix(prefix: &[u8], cursor: &[u8]) -> Vec<u8> {
    if cursor.starts_with(prefix) {
        cursor.to_vec()
    } else {
        get_prefix_end(prefix).unwrap_or_else(|| cursor.to_vec())
    }
}

fn validate_pagination_limit(limit: i64) -> anyhow::Result<(i64, usize)> {
    if limit <= 0 {
        anyhow::bail!("Pagination limit must be greater than zero");
    }

    let page_limit = limit
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("Pagination limit is too large"))?;
    let result_limit =
        usize::try_from(limit).map_err(|_| anyhow::anyhow!("Pagination limit is too large"))?;

    Ok((page_limit, result_limit))
}

/// Local time as RFC 3339 with offset; the frontend parses it with `new Date()`,
/// so it must not carry jiff's default `[Area/City]` suffix.
fn now_rfc3339() -> String {
    let now = jiff::ZonedDateTime::now();
    now.timestamp()
        .display_with_offset(now.offset())
        .to_string()
}

pub fn classify_error(error: &anyhow::Error) -> ErrorKind {
    let error_str = error.to_string().to_lowercase();

    if error_str.contains("authentication failed")
        || error_str.contains("invalid auth")
        || error_str.contains("unauthenticated")
    {
        return ErrorKind::Auth;
    }

    if error_str.contains("permission denied") {
        return ErrorKind::Authz;
    }

    if error_str.contains("transport error")
        || error_str.contains("connection refused")
        || error_str.contains("connection reset")
        || error_str.contains("broken pipe")
        || error_str.contains("connection closed")
        || error_str.contains("timeout")
        || error_str.contains("temporarily unavailable")
        || error_str.contains("dns error")
        || error_str.contains("name resolution")
        || error_str.contains("io error")
        || error_str.contains("stream closed")
    {
        return ErrorKind::Transient;
    }

    if error_str.contains("tls")
        || error_str.contains("certificate")
        || error_str.contains("handshake")
    {
        return ErrorKind::Permanent;
    }

    ErrorKind::Permanent
}

impl EtcdClient {
    pub fn clone_client(&self) -> Client {
        self.client.clone()
    }

    pub fn from_client(client: Client) -> Self {
        // Cloned clients have no config — reconnect is unavailable.
        EtcdClient {
            client,
            config: None,
        }
    }

    pub fn from_client_with_config(client: Client, config: EtcdConfig) -> Self {
        EtcdClient {
            client,
            config: Some(config),
        }
    }

    pub async fn connect(config: &EtcdConfig) -> anyhow::Result<Self> {
        let mut options = ConnectOptions::new();

        if let (Some(username), Some(password)) = (&config.username, &config.password) {
            if !username.is_empty() {
                options = options.with_user(username, password);
            }
        }

        if config.tls_enabled {
            let mut tls_options = etcd_client::TlsOptions::new();

            if let Some(ca_path) = &config.ca_cert_path {
                let ca_cert = tokio::fs::read(ca_path)
                    .await
                    .map_err(|e| anyhow::anyhow!("Failed to read CA cert: {}", e))?;
                let cert = Certificate::from_pem(ca_cert);
                tls_options = tls_options.ca_certificate(cert);
            }

            match (&config.client_cert_path, &config.client_key_path) {
                (Some(cert_path), Some(key_path)) => {
                    let cert = tokio::fs::read(cert_path)
                        .await
                        .map_err(|e| anyhow::anyhow!("Failed to read client cert: {}", e))?;
                    let key = tokio::fs::read(key_path)
                        .await
                        .map_err(|e| anyhow::anyhow!("Failed to read client key: {}", e))?;
                    let identity = Identity::from_pem(cert, key);
                    tls_options = tls_options.identity(identity);
                }
                (Some(_), None) | (None, Some(_)) => {
                    return Err(anyhow::anyhow!(
                        "Both client_cert_path and client_key_path must be provided together"
                    ));
                }
                (None, None) => {}
            }

            if config.skip_verify {
                return Err(anyhow::anyhow!(
                    "skip_verify is not supported: etcd-client's TLS backend (rustls via tonic) \
                     does not expose an API to disable certificate verification. Remove \
                     skip_verify or provide a valid CA certificate via ca_cert_path."
                ));
            }

            options = options.with_tls(tls_options);
        }

        let client = Client::connect([&config.endpoint], Some(options)).await?;

        Ok(EtcdClient {
            client,
            config: Some(config.clone()),
        })
    }

    pub(crate) async fn reconnect(&mut self) -> anyhow::Result<()> {
        let config = self
            .config
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Reconnect unavailable: client was cloned"))?;
        let new_client = Self::connect(config).await?;
        self.client = new_client.client;
        Ok(())
    }

    async fn execute_op<T>(
        &mut self,
        result: Result<T, etcd_client::Error>,
        operation_name: &str,
    ) -> anyhow::Result<T> {
        match result {
            Ok(value) => Ok(value),
            Err(e) => {
                let error = anyhow::Error::from(e);
                match classify_error(&error) {
                    ErrorKind::Transient => {
                        eprintln!(
                            "[etcd] Transient error in {}, attempting reconnect...",
                            operation_name
                        );
                        self.reconnect().await.map_err(|e| {
                            anyhow::anyhow!("Failed to reconnect: {}. Original error: {}", e, error)
                        })?;
                        Err(error)
                    }
                    ErrorKind::Auth => Err(anyhow::anyhow!(
                        "Authentication failed: {}. Please check your credentials.",
                        error
                    )),
                    ErrorKind::Authz => Err(anyhow::anyhow!(
                        "Authorization failed: {}. You may not have permission for this operation.",
                        error
                    )),
                    ErrorKind::Permanent => Err(error),
                }
            }
        }
    }

    fn build_all_keys_pagination_options(
        limit: i64,
        cursor: Option<String>,
        sort_ascending: bool,
        range_start: Option<String>,
        range_end: Option<String>,
    ) -> anyhow::Result<(String, GetOptions)> {
        let sort_order = if sort_ascending {
            SortOrder::Ascend
        } else {
            SortOrder::Descend
        };
        let (page_limit, _) = validate_pagination_limit(limit)?;

        let options = if let Some(cursor_key) = cursor {
            if sort_ascending {
                let key = cursor_key + "\0";
                let mut opts = GetOptions::new()
                    .with_limit(page_limit)
                    .with_sort(SortTarget::Key, sort_order);
                if let Some(end) = range_end {
                    opts = opts.with_range(end);
                } else {
                    opts = opts.with_from_key();
                }
                (key, opts)
            } else {
                let key = range_start.unwrap_or_else(|| "\0".to_string());
                let opts = GetOptions::new()
                    .with_limit(page_limit)
                    .with_sort(SortTarget::Key, sort_order)
                    .with_range(cursor_key);
                (key, opts)
            }
        } else if let Some(start) = range_start {
            let mut opts = GetOptions::new()
                .with_limit(page_limit)
                .with_sort(SortTarget::Key, sort_order);
            if let Some(end) = range_end {
                opts = opts.with_range(end);
            } else {
                opts = opts.with_from_key();
            }
            (start, opts)
        } else if let Some(end) = range_end {
            let key = "\0".to_string();
            let opts = GetOptions::new()
                .with_limit(page_limit)
                .with_sort(SortTarget::Key, sort_order)
                .with_range(end);
            (key, opts)
        } else {
            let key = "\0".to_string();
            let opts = GetOptions::new()
                .with_limit(page_limit)
                .with_sort(SortTarget::Key, sort_order)
                .with_all_keys();
            (key, opts)
        };

        Ok(options)
    }

    fn build_prefix_pagination_options(
        prefix: &str,
        limit: i64,
        cursor: Option<String>,
        sort_ascending: bool,
    ) -> anyhow::Result<(String, GetOptions)> {
        let sort_order = if sort_ascending {
            SortOrder::Ascend
        } else {
            SortOrder::Descend
        };
        let (page_limit, _) = validate_pagination_limit(limit)?;

        let options = if let Some(cursor_key) = cursor {
            if sort_ascending {
                let key = cursor_key + "\0";
                let mut opts = GetOptions::new()
                    .with_limit(page_limit)
                    .with_sort(SortTarget::Key, sort_order);
                if let Some(end) = get_prefix_end(prefix.as_bytes()) {
                    opts = opts.with_range(end);
                } else {
                    opts = opts.with_from_key();
                }
                (key, opts)
            } else {
                let key = prefix.to_string();
                let opts = GetOptions::new()
                    .with_limit(page_limit)
                    .with_sort(SortTarget::Key, sort_order)
                    .with_range(range_for_descending_prefix(
                        prefix.as_bytes(),
                        cursor_key.as_bytes(),
                    ));
                (key, opts)
            }
        } else {
            let key = prefix.to_string();
            let opts = GetOptions::new()
                .with_limit(page_limit)
                .with_sort(SortTarget::Key, sort_order)
                .with_prefix();
            (key, opts)
        };

        Ok(options)
    }

    async fn get_with_transient_retry(
        &mut self,
        key: String,
        options: GetOptions,
        operation_name: &str,
    ) -> anyhow::Result<GetResponse> {
        let opts = options.clone();
        let result = self.client.get(key.clone(), Some(opts)).await;
        match self.execute_op(result, operation_name).await {
            Ok(r) => Ok(r),
            Err(e) if classify_error(&e) == ErrorKind::Transient => {
                let result = self.client.get(key, Some(options)).await;
                self.execute_op(result, operation_name).await
            }
            Err(e) => Err(e),
        }
    }

    pub async fn get_all_keys(
        &mut self,
        limit: i64,
        cursor: Option<String>,
        sort_ascending: bool,
        range_start: Option<String>,
        range_end: Option<String>,
    ) -> anyhow::Result<(Vec<EtcdKey>, bool)> {
        let (_, result_limit) = validate_pagination_limit(limit)?;
        let (key, options) = Self::build_all_keys_pagination_options(
            limit,
            cursor,
            sort_ascending,
            range_start,
            range_end,
        )?;
        let resp = self
            .get_with_transient_retry(key, options, "get_all_keys")
            .await?;

        let keys: Vec<EtcdKey> = resp
            .kvs()
            .iter()
            .take(result_limit)
            .map(|kv| EtcdKey {
                key: kv.key_str().unwrap_or_default().to_string(),
                value: kv.value_str().unwrap_or_default().to_string(),
                version: kv.version(),
                create_revision: kv.create_revision(),
                mod_revision: kv.mod_revision(),
                lease: kv.lease(),
            })
            .collect();

        let has_more = resp.kvs().len() > result_limit;
        Ok((keys, has_more))
    }

    pub async fn get_key(&mut self, key: &str) -> anyhow::Result<Option<EtcdKey>> {
        let key = key.to_string();
        let resp = self
            .get_with_transient_retry(key, GetOptions::new(), "get_key")
            .await?;

        Ok(resp.kvs().first().map(|kv| EtcdKey {
            key: kv.key_str().unwrap_or_default().to_string(),
            value: kv.value_str().unwrap_or_default().to_string(),
            version: kv.version(),
            create_revision: kv.create_revision(),
            mod_revision: kv.mod_revision(),
            lease: kv.lease(),
        }))
    }

    pub async fn put_key(
        &mut self,
        key: &str,
        value: &str,
        lease_id: Option<i64>,
    ) -> anyhow::Result<EtcdKey> {
        let mut options = PutOptions::new();
        if let Some(lease) = lease_id {
            options = options.with_lease(lease);
        }
        let k = key.to_string();
        let v = value.to_string();
        let opts = options.clone();
        let result = self.client.put(k.clone(), v.clone(), Some(opts)).await;
        self.execute_op(result, "put_key").await?;

        let resp = self
            .get_with_transient_retry(k, GetOptions::new(), "put_key (verify)")
            .await?;

        resp.kvs()
            .first()
            .map(|kv| EtcdKey {
                key: kv.key_str().unwrap_or_default().to_string(),
                value: kv.value_str().unwrap_or_default().to_string(),
                version: kv.version(),
                create_revision: kv.create_revision(),
                mod_revision: kv.mod_revision(),
                lease: kv.lease(),
            })
            .ok_or_else(|| anyhow::anyhow!("Failed to retrieve updated key"))
    }

    pub async fn delete_key(&mut self, key: &str) -> anyhow::Result<()> {
        let result = self.client.delete(key, None).await;
        self.execute_op(result, "delete_key").await?;
        Ok(())
    }

    pub async fn delete_keys<F>(
        &mut self,
        keys: &[String],
        mut progress_callback: Option<F>,
    ) -> anyhow::Result<usize>
    where
        F: FnMut(usize, usize),
    {
        let total = keys.len();
        let mut deleted_count = 0;
        for key in keys {
            let result = self.client.delete(key.as_str(), None).await;
            match self.execute_op(result, "delete_keys").await {
                Ok(_) => {
                    deleted_count += 1;
                    if let Some(ref mut cb) = progress_callback {
                        cb(deleted_count, total);
                    }
                }
                Err(e) => {
                    return Err(anyhow::anyhow!(
                        "Failed to delete key after {} successes: {}",
                        deleted_count,
                        e
                    ));
                }
            }
        }
        Ok(deleted_count)
    }

    pub async fn get_keys_with_prefix(
        &mut self,
        prefix: &str,
        limit: i64,
        cursor: Option<String>,
        sort_ascending: bool,
    ) -> anyhow::Result<(Vec<EtcdKey>, bool)> {
        let (_, result_limit) = validate_pagination_limit(limit)?;
        let (key, options) =
            Self::build_prefix_pagination_options(prefix, limit, cursor, sort_ascending)?;
        let resp = self
            .get_with_transient_retry(key, options, "get_keys_with_prefix")
            .await?;

        let keys: Vec<EtcdKey> = resp
            .kvs()
            .iter()
            .take(result_limit)
            .map(|kv| EtcdKey {
                key: kv.key_str().unwrap_or_default().to_string(),
                value: kv.value_str().unwrap_or_default().to_string(),
                version: kv.version(),
                create_revision: kv.create_revision(),
                mod_revision: kv.mod_revision(),
                lease: kv.lease(),
            })
            .collect();

        let has_more = resp.kvs().len() > result_limit;
        Ok((keys, has_more))
    }

    pub async fn status(&mut self) -> anyhow::Result<etcd_client::StatusResponse> {
        let status = self.client.status().await?;
        Ok(status)
    }

    pub async fn lease_grant(&mut self, ttl: i64) -> anyhow::Result<i64> {
        let resp = self.client.lease_grant(ttl, None).await?;
        Ok(resp.id())
    }

    pub async fn lease_revoke(&mut self, lease_id: i64) -> anyhow::Result<()> {
        self.client.lease_revoke(lease_id).await?;
        Ok(())
    }

    pub async fn lease_keepalive(&mut self, lease_id: i64) -> anyhow::Result<()> {
        let (mut keeper, _) = self.client.lease_keep_alive(lease_id).await?;
        keeper.keep_alive().await?;
        Ok(())
    }

    pub async fn lease_time_to_live(&mut self, lease_id: i64) -> anyhow::Result<LeaseInfo> {
        let resp = self.client.lease_time_to_live(lease_id, None).await?;
        Ok(LeaseInfo {
            id: resp.id(),
            ttl: resp.ttl(),
            granted_ttl: resp.granted_ttl(),
            keys: resp
                .keys()
                .iter()
                .map(|k| String::from_utf8_lossy(k).to_string())
                .collect(),
        })
    }

    pub async fn lease_list(&mut self) -> anyhow::Result<Vec<i64>> {
        let resp = self.client.leases().await?;
        Ok(resp.leases().iter().map(|l| l.id()).collect())
    }

    pub async fn cluster_status(&mut self) -> anyhow::Result<ClusterStatus> {
        let status = self.client.status().await?;
        let member_list = self.client.member_list().await?;

        let leader_id = status.leader().to_string();
        let header = status
            .header()
            .ok_or_else(|| anyhow::anyhow!("Status response missing header"))?;
        let current_member_id = header.member_id().to_string();
        let cluster_id = header.cluster_id().to_string();

        let members: Vec<ClusterMember> = member_list
            .members()
            .iter()
            .map(|m| {
                let member_id = m.id().to_string();
                ClusterMember {
                    id: member_id.clone(),
                    name: m.name().to_string(),
                    peer_urls: m.peer_urls().iter().map(|s| s.to_string()).collect(),
                    client_urls: m.client_urls().iter().map(|s| s.to_string()).collect(),
                    is_leader: member_id == leader_id,
                    health: if member_id == current_member_id {
                        "healthy".to_string()
                    } else {
                        "unknown".to_string()
                    },
                }
            })
            .collect();

        Ok(ClusterStatus {
            cluster_id,
            member_id: current_member_id,
            leader_id,
            raft_term: status.raft_term() as i64,
            raft_index: status.raft_index() as i64,
            db_size: status.db_size(),
            db_size_in_use: status.raft_used_db_size(),
            version: status.version().to_string(),
            members,
        })
    }

    pub async fn watch_key<F>(
        &mut self,
        watch_id: String,
        key: String,
        is_prefix: bool,
        mut event_handler: F,
    ) -> anyhow::Result<WatchHandle>
    where
        F: FnMut(WatchEvent) + Send + 'static,
    {
        let (cancel_tx, mut cancel_rx) = mpsc::channel::<()>(1);

        let mut watch_client = self.client.clone();

        let task_handle = tokio::spawn(async move {
            let mut options = WatchOptions::new();
            if is_prefix {
                options = options.with_prefix();
            }
            options = options.with_prev_key();

            let mut stream = match watch_client.watch(key, Some(options)).await {
                Ok(result) => result,
                Err(e) => {
                    eprintln!("Failed to start watch: {}", e);
                    return;
                }
            };

            loop {
                tokio::select! {
                    msg = stream.message() => {
                        match msg {
                            Ok(Some(response)) => {
                                for event in response.events() {
                                    let event_type = match event.event_type() {
                                        EventType::Put => "PUT",
                                        EventType::Delete => "DELETE",
                                    };

                                    let kv = event.kv();
                                    let prev_kv = event.prev_kv();

                                    let watch_event = WatchEvent {
                                        watch_id: watch_id.clone(),
                                        event_type: event_type.to_string(),
                                        key: kv.as_ref().map(|k| k.key_str().unwrap_or_default().to_string()).unwrap_or_default(),
                                        value: kv.as_ref().map(|k| k.value_str().unwrap_or_default().to_string()),
                                        prev_value: prev_kv.as_ref().map(|k| k.value_str().unwrap_or_default().to_string()),
                                        revision: kv.as_ref().map(|k| k.mod_revision()).unwrap_or(0),
                                        timestamp: now_rfc3339(),
                                    };

                                    event_handler(watch_event);
                                }
                            }
                            Ok(None) => {
                                break;
                            }
                            Err(e) => {
                                eprintln!("Watch stream error: {}", e);
                                break;
                            }
                        }
                    }
                    _ = cancel_rx.recv() => {
                        break;
                    }
                }
            }
        });

        Ok(WatchHandle {
            cancel_tx,
            task_handle,
        })
    }

    pub async fn snapshot<P: AsRef<Path>>(
        &mut self,
        file_path: P,
        progress_callback: Option<impl Fn(u64, u64) + Send>,
    ) -> anyhow::Result<u64> {
        let mut file = File::create(file_path).await?;
        let mut maintenance_client = self.client.maintenance_client();
        let mut stream = maintenance_client.snapshot().await?;

        let mut total_written: u64 = 0;
        let mut total_size: u64 = 0;

        while let Some(response) = stream.message().await? {
            let blob = response.blob();
            file.write_all(blob).await?;
            total_written += blob.len() as u64;

            if total_size == 0 {
                total_size = response.remaining_bytes();
            }

            if let Some(ref callback) = progress_callback {
                callback(total_written, total_size);
            }
        }

        file.flush().await?;
        Ok(total_written)
    }

    fn map_code_5_error(msg: &str, user: Option<&str>, role: Option<&str>) -> AuthError {
        let is_role_err = msg.to_lowercase().contains("role");
        let is_user_err = msg.to_lowercase().contains("user");
        if is_role_err {
            if let Some(name) = role {
                return AuthError::RoleNotFound(name.to_string());
            }
        } else if is_user_err {
            if let Some(name) = user {
                return AuthError::UserNotFound(name.to_string());
            }
        }
        if let Some(name) = user {
            AuthError::UserNotFound(name.to_string())
        } else if let Some(name) = role {
            AuthError::RoleNotFound(name.to_string())
        } else {
            AuthError::EtcdError(msg.to_string())
        }
    }

    fn map_code_6_error(msg: &str, user: Option<&str>, role: Option<&str>) -> AuthError {
        let is_role_err = msg.to_lowercase().contains("role");
        let is_user_err = msg.to_lowercase().contains("user");
        if is_role_err {
            if let Some(name) = role {
                return AuthError::RoleAlreadyExists(name.to_string());
            }
        } else if is_user_err {
            if let Some(name) = user {
                return AuthError::UserAlreadyExists(name.to_string());
            }
        }
        if let Some(name) = user {
            AuthError::UserAlreadyExists(name.to_string())
        } else if let Some(name) = role {
            AuthError::RoleAlreadyExists(name.to_string())
        } else {
            AuthError::EtcdError(msg.to_string())
        }
    }

    fn map_etcd_auth_error(
        e: etcd_client::Error,
        user: Option<&str>,
        role: Option<&str>,
    ) -> AuthError {
        match e {
            etcd_client::Error::GRpcStatus(status) => {
                let code = status.code() as i32;
                let msg = status.message().to_string();
                match code {
                    16 => AuthError::AuthFailed(msg),
                    7 => AuthError::PermissionDenied(msg),
                    5 => Self::map_code_5_error(&msg, user, role),
                    6 => Self::map_code_6_error(&msg, user, role),
                    9 => AuthError::AuthNotEnabled,
                    _ => AuthError::EtcdError(msg),
                }
            }
            _ => AuthError::EtcdError(e.to_string()),
        }
    }

    pub async fn auth_status(&mut self) -> anyhow::Result<AuthStatus> {
        match self.client.user_list().await {
            Ok(_) => Ok(AuthStatus {
                enabled: false,
                auth_revision: 0,
            }),
            Err(e) => match Self::map_etcd_auth_error(e, None, None) {
                AuthError::AuthFailed(_) | AuthError::PermissionDenied(_) => Ok(AuthStatus {
                    enabled: true,
                    auth_revision: 0,
                }),
                AuthError::AuthNotEnabled => Ok(AuthStatus {
                    enabled: false,
                    auth_revision: 0,
                }),
                other => Err(anyhow::Error::from(other)),
            },
        }
    }

    pub async fn auth_enable(&mut self) -> anyhow::Result<()> {
        self.client
            .auth_enable()
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, None, None)))
    }

    pub async fn auth_disable(&mut self) -> anyhow::Result<()> {
        self.client
            .auth_disable()
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, None, None)))
    }

    pub async fn user_list(&mut self) -> anyhow::Result<Vec<EtcdUser>> {
        let resp = self
            .client
            .user_list()
            .await
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, None, None)))?;
        let mut users = Vec::new();
        for name in resp.users() {
            let user_resp =
                self.client.user_get(name).await.map_err(|e| {
                    anyhow::Error::from(Self::map_etcd_auth_error(e, Some(name), None))
                })?;
            users.push(EtcdUser {
                name: name.clone(),
                roles: user_resp.roles().iter().map(|r| r.to_string()).collect(),
            });
        }
        Ok(users)
    }

    pub async fn user_add(&mut self, name: &str, password: &str) -> anyhow::Result<()> {
        self.client
            .user_add(name, password, None)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, Some(name), None)))
    }

    pub async fn user_delete(&mut self, name: &str) -> anyhow::Result<()> {
        self.client
            .user_delete(name)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, Some(name), None)))
    }

    pub async fn user_grant_role(&mut self, user: &str, role: &str) -> anyhow::Result<()> {
        self.client
            .user_grant_role(user, role)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, Some(user), Some(role))))
    }

    pub async fn user_revoke_role(&mut self, user: &str, role: &str) -> anyhow::Result<()> {
        self.client
            .user_revoke_role(user, role)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, Some(user), Some(role))))
    }

    pub async fn role_list(&mut self) -> anyhow::Result<Vec<EtcdRole>> {
        let resp = self
            .client
            .role_list()
            .await
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, None, None)))?;
        Ok(resp
            .roles()
            .iter()
            .map(|r| EtcdRole {
                name: r.to_string(),
            })
            .collect())
    }

    pub async fn role_add(&mut self, name: &str) -> anyhow::Result<()> {
        self.client
            .role_add(name)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, None, Some(name))))
    }

    pub async fn role_delete(&mut self, name: &str) -> anyhow::Result<()> {
        self.client
            .role_delete(name)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, None, Some(name))))
    }

    pub async fn role_get_permissions(
        &mut self,
        role: &str,
    ) -> anyhow::Result<EtcdRolePermissions> {
        let resp = self
            .client
            .role_get(role)
            .await
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, None, Some(role))))?;
        let permissions = resp
            .permissions()
            .iter()
            .map(|p| Permission {
                perm_type: match p.get_type() {
                    t if t == PermissionType::Read as i32 => "read".to_string(),
                    t if t == PermissionType::Write as i32 => "write".to_string(),
                    t if t == PermissionType::Readwrite as i32 => "readwrite".to_string(),
                    _ => "unknown".to_string(),
                },
                key: String::from_utf8_lossy(p.key()).to_string(),
                range_end: {
                    let re = p.range_end();
                    if re.is_empty() {
                        None
                    } else {
                        Some(String::from_utf8_lossy(re).to_string())
                    }
                },
            })
            .collect();
        Ok(EtcdRolePermissions {
            role: role.to_string(),
            permissions,
        })
    }

    pub async fn role_grant_permission(
        &mut self,
        role: &str,
        perm_type: &str,
        key: &str,
        range_end: Option<&str>,
    ) -> anyhow::Result<()> {
        let etcd_perm_type = match perm_type.to_lowercase().as_str() {
            "read" => PermissionType::Read,
            "write" => PermissionType::Write,
            "readwrite" => PermissionType::Readwrite,
            _ => return Err(AuthError::InvalidPermissionType(perm_type.to_string()).into()),
        };
        let mut perm = etcd_client::Permission::new(etcd_perm_type, key);
        if let Some(range_end) = range_end {
            perm = perm.with_range_end(range_end);
        }
        self.client
            .role_grant_permission(role, perm)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, None, Some(role))))
    }

    pub async fn role_revoke_permission(
        &mut self,
        role: &str,
        key: &str,
        range_end: Option<&str>,
    ) -> anyhow::Result<()> {
        let options = range_end.map(|re| RoleRevokePermissionOptions::new().with_range_end(re));
        self.client
            .role_revoke_permission(role, key, options)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::from(Self::map_etcd_auth_error(e, None, Some(role))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tls_provider_prefers_hybrid_post_quantum_key_exchange() {
        // Run the same startup installation main() uses, then build a config
        // the way tonic does and assert it offers X25519MLKEM768 first, so
        // etcd TLS negotiates hybrid post-quantum key exchange. No other test
        // installs a provider, so this runs with a fresh process default.
        install_tls_crypto_provider();
        let config = rustls::ClientConfig::builder()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        let provider = config.crypto_provider();

        assert_eq!(
            provider.kx_groups.first().map(|group| group.name()),
            Some(rustls::NamedGroup::X25519MLKEM768),
            "expected X25519MLKEM768 as the preferred key exchange group"
        );
    }

    fn assert_get_options_debug(
        options: GetOptions,
        expected_limit: i64,
        expected_range_end: &[u8],
        expected_from_key: bool,
        expected_prefix: bool,
        expected_all_keys: bool,
    ) {
        let debug = format!("{options:?}");

        assert!(
            debug.contains(&format!("limit: {expected_limit}")),
            "expected limit {expected_limit} in {debug}",
        );
        assert!(
            debug.contains(&format!("range_end: {expected_range_end:?}")),
            "expected range_end {expected_range_end:?} in {debug}",
        );
        assert!(
            debug.contains(&format!("with_from_key: {expected_from_key}")),
            "expected with_from_key {expected_from_key} in {debug}",
        );
        assert!(
            debug.contains(&format!("with_prefix: {expected_prefix}")),
            "expected with_prefix {expected_prefix} in {debug}",
        );
        assert!(
            debug.contains(&format!("with_all_keys: {expected_all_keys}")),
            "expected with_all_keys {expected_all_keys} in {debug}",
        );
    }

    #[test]
    fn test_validate_pagination_limit_rejects_non_positive_values() {
        assert!(validate_pagination_limit(0).is_err());
        assert!(validate_pagination_limit(-1).is_err());
    }

    #[test]
    fn test_validate_pagination_limit_rejects_overflowing_page_limit() {
        assert!(validate_pagination_limit(i64::MAX).is_err());
    }

    #[test]
    fn test_validate_pagination_limit_returns_safe_page_and_result_limits() {
        let (page_limit, result_limit) =
            validate_pagination_limit(50).expect("validate positive pagination limit");

        assert_eq!(page_limit, 51);
        assert_eq!(result_limit, 50);
    }

    #[test]
    fn test_all_keys_pagination_options_cover_cursor_and_range_branches() {
        let cases = vec![
            (
                "ascending cursor without range end uses from_key after cursor",
                10,
                Some("/b".to_string()),
                true,
                None,
                None,
                "/b\0".to_string(),
                Vec::new(),
                true,
                false,
                false,
            ),
            (
                "ascending cursor with range end keeps bounded range",
                10,
                Some("/b".to_string()),
                true,
                None,
                Some("/z".to_string()),
                "/b\0".to_string(),
                b"/z".to_vec(),
                false,
                false,
                false,
            ),
            (
                "descending cursor uses range_start and cursor range",
                10,
                Some("/m".to_string()),
                false,
                Some("/a".to_string()),
                None,
                "/a".to_string(),
                b"/m".to_vec(),
                false,
                false,
                false,
            ),
            (
                "start-only range without cursor uses from_key",
                10,
                None,
                true,
                Some("/a".to_string()),
                None,
                "/a".to_string(),
                Vec::new(),
                true,
                false,
                false,
            ),
            (
                "end-only range starts from null key",
                10,
                None,
                true,
                None,
                Some("/z".to_string()),
                "\0".to_string(),
                b"/z".to_vec(),
                false,
                false,
                false,
            ),
            (
                "unbounded range requests all keys",
                10,
                None,
                true,
                None,
                None,
                "\0".to_string(),
                Vec::new(),
                false,
                false,
                true,
            ),
        ];

        for (
            name,
            limit,
            cursor,
            sort_ascending,
            range_start,
            range_end,
            expected_key,
            expected_range_end,
            expected_from_key,
            expected_prefix,
            expected_all_keys,
        ) in cases
        {
            let (key, options) = EtcdClient::build_all_keys_pagination_options(
                limit,
                cursor,
                sort_ascending,
                range_start,
                range_end,
            )
            .unwrap_or_else(|error| panic!("{name}: {error}"));

            assert_eq!(key, expected_key, "{name}");
            assert_get_options_debug(
                options,
                limit + 1,
                &expected_range_end,
                expected_from_key,
                expected_prefix,
                expected_all_keys,
            );
        }
    }

    #[test]
    fn test_prefix_pagination_options_cover_prefix_end_branches() {
        let cases = vec![
            (
                "ascending cursor with finite prefix uses prefix end range",
                "/app/",
                25,
                Some("/app/key".to_string()),
                true,
                "/app/key\0".to_string(),
                b"/app0".to_vec(),
                false,
                false,
            ),
            (
                "descending cursor inside prefix ranges to cursor",
                "/app/",
                25,
                Some("/app/key".to_string()),
                false,
                "/app/".to_string(),
                b"/app/key".to_vec(),
                false,
                false,
            ),
            (
                "descending cursor outside prefix ranges to prefix end",
                "/app/",
                25,
                Some("/other/key".to_string()),
                false,
                "/app/".to_string(),
                b"/app0".to_vec(),
                false,
                false,
            ),
            (
                "prefix without cursor uses with_prefix",
                "/app/",
                25,
                None,
                true,
                "/app/".to_string(),
                Vec::new(),
                false,
                true,
            ),
        ];

        for (
            name,
            prefix,
            limit,
            cursor,
            sort_ascending,
            expected_key,
            expected_range_end,
            expected_from_key,
            expected_prefix,
        ) in cases
        {
            let (key, options) =
                EtcdClient::build_prefix_pagination_options(prefix, limit, cursor, sort_ascending)
                    .unwrap_or_else(|error| panic!("{name}: {error}"));

            assert_eq!(key, expected_key, "{name}");
            assert_get_options_debug(
                options,
                limit + 1,
                &expected_range_end,
                expected_from_key,
                expected_prefix,
                false,
            );
        }
    }

    #[test]
    fn test_prefix_end_and_descending_prefix_range_helpers_cover_max_byte_prefixes() {
        assert_eq!(get_prefix_end(b"/app/"), Some(b"/app0".to_vec()));
        assert_eq!(get_prefix_end(&[0xFF]), None);
        assert_eq!(
            range_for_descending_prefix(&[0xFF], b"cursor"),
            b"cursor".to_vec()
        );
    }

    #[test]
    fn test_etcd_config_default() {
        let config = EtcdConfig {
            endpoint: "localhost:2379".to_string(),
            username: None,
            password: None,
            tls_enabled: false,
            ca_cert_path: None,
            client_cert_path: None,
            client_key_path: None,
            skip_verify: false,
        };

        assert_eq!(config.endpoint, "localhost:2379");
        assert!(!config.tls_enabled);
        assert!(!config.skip_verify);
    }

    #[test]
    fn test_etcd_key_creation() {
        let key = EtcdKey {
            key: "/test/key".to_string(),
            value: "test_value".to_string(),
            version: 1,
            create_revision: 100,
            mod_revision: 100,
            lease: 0,
        };

        assert_eq!(key.key, "/test/key");
        assert_eq!(key.value, "test_value");
        assert_eq!(key.version, 1);
        assert_eq!(key.create_revision, 100);
        assert_eq!(key.mod_revision, 100);
        assert_eq!(key.lease, 0);
    }

    #[test]
    fn test_lease_info_creation() {
        let lease = LeaseInfo {
            id: 123456,
            ttl: 60,
            granted_ttl: 60,
            keys: vec!["/key1".to_string(), "/key2".to_string()],
        };

        assert_eq!(lease.id, 123456);
        assert_eq!(lease.ttl, 60);
        assert_eq!(lease.granted_ttl, 60);
        assert_eq!(lease.keys.len(), 2);
        assert_eq!(lease.keys[0], "/key1");
    }

    #[test]
    fn test_watch_event_creation() {
        let event = WatchEvent {
            watch_id: "watch-123".to_string(),
            event_type: "PUT".to_string(),
            key: "/test/key".to_string(),
            value: Some("value".to_string()),
            prev_value: None,
            revision: 200,
            timestamp: "2024-01-01T00:00:00Z".to_string(),
        };

        assert_eq!(event.watch_id, "watch-123");
        assert_eq!(event.event_type, "PUT");
        assert_eq!(event.revision, 200);
        assert!(event.value.is_some());
        assert!(event.prev_value.is_none());
    }

    #[test]
    fn test_cluster_member_creation() {
        let member = ClusterMember {
            id: "member-1".to_string(),
            name: "etcd-1".to_string(),
            peer_urls: vec!["http://192.168.1.1:2380".to_string()],
            client_urls: vec!["http://192.168.1.1:2379".to_string()],
            is_leader: true,
            health: "healthy".to_string(),
        };

        assert!(member.is_leader);
        assert_eq!(member.name, "etcd-1");
        assert_eq!(member.health, "healthy");
    }

    #[test]
    fn test_cluster_status_creation() {
        let status = ClusterStatus {
            cluster_id: "cluster-1".to_string(),
            member_id: "member-1".to_string(),
            leader_id: "member-1".to_string(),
            raft_term: 5,
            raft_index: 1000,
            db_size: 1024000,
            db_size_in_use: 512000,
            version: "3.5.0".to_string(),
            members: vec![],
        };

        assert_eq!(status.raft_term, 5);
        assert_eq!(status.db_size, 1024000);
        assert_eq!(status.version, "3.5.0");
    }

    #[test]
    fn test_auth_status_creation() {
        let status = AuthStatus {
            enabled: true,
            auth_revision: 10,
        };

        assert!(status.enabled);
        assert_eq!(status.auth_revision, 10);
    }

    #[test]
    fn test_etcd_user_creation() {
        let user = EtcdUser {
            name: "admin".to_string(),
            roles: vec!["root".to_string(), "readwrite".to_string()],
        };

        assert_eq!(user.name, "admin");
        assert_eq!(user.roles.len(), 2);
        assert_eq!(user.roles[0], "root");
    }

    #[test]
    fn test_etcd_role_creation() {
        let role = EtcdRole {
            name: "readonly".to_string(),
        };

        assert_eq!(role.name, "readonly");
    }

    #[test]
    fn test_permission_creation() {
        let perm = Permission {
            perm_type: "READ".to_string(),
            key: "/config/".to_string(),
            range_end: Some("/config0".to_string()),
        };

        assert_eq!(perm.perm_type, "READ");
        assert!(perm.range_end.is_some());
    }

    #[test]
    fn test_etcd_config_serialization() {
        let config = EtcdConfig {
            endpoint: "localhost:2379".to_string(),
            username: Some("admin".to_string()),
            password: Some("secret".to_string()),
            tls_enabled: true,
            ca_cert_path: Some("/path/to/ca.pem".to_string()),
            client_cert_path: Some("/path/to/cert.pem".to_string()),
            client_key_path: Some("/path/to/key.pem".to_string()),
            skip_verify: true,
        };

        let json = serde_json::to_string(&config).expect("serialize etcd config");
        assert!(json.contains("localhost:2379"));
        assert!(json.contains("tls_enabled"));

        let deserialized: EtcdConfig =
            serde_json::from_str(&json).expect("deserialize etcd config");
        assert_eq!(deserialized.endpoint, config.endpoint);
        assert_eq!(deserialized.tls_enabled, config.tls_enabled);
    }

    #[test]
    fn test_etcd_key_serialization() {
        let key = EtcdKey {
            key: "/test".to_string(),
            value: "value".to_string(),
            version: 1,
            create_revision: 100,
            mod_revision: 200,
            lease: 0,
        };

        let json = serde_json::to_string(&key).expect("serialize etcd key");
        let deserialized: EtcdKey = serde_json::from_str(&json).expect("deserialize etcd key");

        assert_eq!(deserialized.key, key.key);
        assert_eq!(deserialized.mod_revision, key.mod_revision);
    }

    #[test]
    fn test_classify_error_auth() {
        assert_eq!(
            classify_error(&anyhow::anyhow!("authentication failed")),
            ErrorKind::Auth
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("invalid auth token")),
            ErrorKind::Auth
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("unauthenticated request")),
            ErrorKind::Auth
        );
    }

    #[test]
    fn test_classify_error_authz() {
        assert_eq!(
            classify_error(&anyhow::anyhow!("permission denied")),
            ErrorKind::Authz
        );
    }

    #[test]
    fn test_classify_error_transient() {
        assert_eq!(
            classify_error(&anyhow::anyhow!("transport error")),
            ErrorKind::Transient
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("connection refused")),
            ErrorKind::Transient
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("timeout")),
            ErrorKind::Transient
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("io error")),
            ErrorKind::Transient
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("stream closed")),
            ErrorKind::Transient
        );
    }

    #[test]
    fn test_classify_error_permanent() {
        assert_eq!(
            classify_error(&anyhow::anyhow!("tls handshake failed")),
            ErrorKind::Permanent
        );
        assert_eq!(
            classify_error(&anyhow::anyhow!("certificate validation error")),
            ErrorKind::Permanent
        );
    }

    #[test]
    fn test_classify_error_default_permanent() {
        assert_eq!(
            classify_error(&anyhow::anyhow!("some random error")),
            ErrorKind::Permanent
        );
    }

    #[test]
    fn test_map_code_5_error_prefers_role_when_message_contains_role() {
        let err = EtcdClient::map_code_5_error("role not found", None, Some("admin"));
        assert_eq!(err, AuthError::RoleNotFound("admin".to_string()));
    }

    #[test]
    fn test_map_code_5_error_prefers_user_when_message_contains_user() {
        let err = EtcdClient::map_code_5_error("user not found", Some("alice"), None);
        assert_eq!(err, AuthError::UserNotFound("alice".to_string()));
    }

    #[test]
    fn test_map_code_5_error_fallback_to_user() {
        let err = EtcdClient::map_code_5_error("not found", Some("alice"), None);
        assert_eq!(err, AuthError::UserNotFound("alice".to_string()));
    }

    #[test]
    fn test_map_code_5_error_fallback_to_role() {
        let err = EtcdClient::map_code_5_error("not found", None, Some("admin"));
        assert_eq!(err, AuthError::RoleNotFound("admin".to_string()));
    }

    #[test]
    fn test_map_code_5_error_fallback_to_etcd_error() {
        let err = EtcdClient::map_code_5_error("unknown error", None, None);
        assert_eq!(err, AuthError::EtcdError("unknown error".to_string()));
    }

    #[test]
    fn test_map_code_6_error_prefers_role_when_message_contains_role() {
        let err = EtcdClient::map_code_6_error("role already exists", None, Some("admin"));
        assert_eq!(err, AuthError::RoleAlreadyExists("admin".to_string()));
    }

    #[test]
    fn test_map_code_6_error_prefers_user_when_message_contains_user() {
        let err = EtcdClient::map_code_6_error("user already exists", Some("alice"), None);
        assert_eq!(err, AuthError::UserAlreadyExists("alice".to_string()));
    }

    #[test]
    fn test_map_code_6_error_fallback_to_user() {
        let err = EtcdClient::map_code_6_error("already exists", Some("alice"), None);
        assert_eq!(err, AuthError::UserAlreadyExists("alice".to_string()));
    }

    #[test]
    fn test_map_code_6_error_fallback_to_role() {
        let err = EtcdClient::map_code_6_error("already exists", None, Some("admin"));
        assert_eq!(err, AuthError::RoleAlreadyExists("admin".to_string()));
    }

    #[test]
    fn test_map_code_6_error_fallback_to_etcd_error() {
        let err = EtcdClient::map_code_6_error("unknown error", None, None);
        assert_eq!(err, AuthError::EtcdError("unknown error".to_string()));
    }

    #[test]
    fn test_map_etcd_auth_error_maps_auth_failed() {
        let status = tonic::Status::unauthenticated("bad credentials");
        let err = etcd_client::Error::GRpcStatus(status);
        let mapped = EtcdClient::map_etcd_auth_error(err, None, None);
        assert_eq!(mapped, AuthError::AuthFailed("bad credentials".to_string()));
    }

    #[test]
    fn test_map_etcd_auth_error_maps_permission_denied() {
        let status = tonic::Status::permission_denied("no access");
        let err = etcd_client::Error::GRpcStatus(status);
        let mapped = EtcdClient::map_etcd_auth_error(err, None, None);
        assert_eq!(mapped, AuthError::PermissionDenied("no access".to_string()));
    }

    #[test]
    fn test_map_etcd_auth_error_maps_auth_not_enabled() {
        let status = tonic::Status::failed_precondition("auth not enabled");
        let err = etcd_client::Error::GRpcStatus(status);
        let mapped = EtcdClient::map_etcd_auth_error(err, None, None);
        assert_eq!(mapped, AuthError::AuthNotEnabled);
    }

    #[test]
    fn test_map_etcd_auth_error_maps_code_5_to_not_found() {
        let status = tonic::Status::not_found("user not found");
        let err = etcd_client::Error::GRpcStatus(status);
        let mapped = EtcdClient::map_etcd_auth_error(err, Some("alice"), None);
        assert_eq!(mapped, AuthError::UserNotFound("alice".to_string()));
    }

    #[test]
    fn test_map_etcd_auth_error_maps_code_6_to_already_exists() {
        let status = tonic::Status::already_exists("user already exists");
        let err = etcd_client::Error::GRpcStatus(status);
        let mapped = EtcdClient::map_etcd_auth_error(err, Some("alice"), None);
        assert_eq!(mapped, AuthError::UserAlreadyExists("alice".to_string()));
    }

    #[test]
    fn test_map_etcd_auth_error_fallback_to_etcd_error() {
        let status = tonic::Status::internal("internal server error");
        let err = etcd_client::Error::GRpcStatus(status);
        let mapped = EtcdClient::map_etcd_auth_error(err, None, None);
        assert_eq!(
            mapped,
            AuthError::EtcdError("internal server error".to_string())
        );
    }

    #[test]
    fn test_map_etcd_auth_error_non_grpc_error() {
        let err = etcd_client::Error::InvalidArgs("bad args".to_string());
        let mapped = EtcdClient::map_etcd_auth_error(err, None, None);
        assert_eq!(
            mapped,
            AuthError::EtcdError("invalid arguments: bad args".to_string())
        );
    }

    #[test]
    fn test_now_rfc3339_is_plain_rfc3339() {
        let s = now_rfc3339();
        assert!(!s.contains('['), "unexpected IANA suffix: {s}");
        assert!(s.parse::<jiff::Timestamp>().is_ok(), "not RFC 3339: {s}");
    }
}
