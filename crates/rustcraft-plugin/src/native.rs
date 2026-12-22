//! RCPL-backed native plugin execution for RustCraft.
//!
//! Native plugins stay behind [`NativePluginHost`]. The UI and agent layers
//! interact with RustCraft's plugin API, while this adapter owns package
//! extraction, native lifecycle, and translation of plugin messages into IDE
//! activity events.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::c_void;
use std::path::{Component, Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, RwLock};

use rcpl_runtime::{
    HostServiceError, HostServices, LogLevel, PluginEvent, PluginId, PluginManager,
};
use rustcraft_core::events::{AgentActivity, AgentActivityKind, AgentId, IdeEvent};
use tokio::sync::broadcast;

use crate::package::{self, PackageError};

/// Errors returned by the RCPL-backed native plugin host.
#[derive(Debug, thiserror::Error)]
pub enum NativePluginError {
    #[error("native plugin host has not been initialized")]
    HostNotInitialized,
    #[error("native plugin '{0}' is not registered")]
    NotRegistered(String),
    #[error("native plugin requests capabilities that RustCraft has not approved: {0:?}")]
    CapabilitiesNotApproved(Vec<String>),
    #[error(
        "native plugin package API version {package} is newer than supported version {supported}"
    )]
    IncompatibleApi { package: u32, supported: u32 },
    #[error("native plugin service '{0}' is already registered")]
    DuplicateService(String),
    #[error(transparent)]
    Package(#[from] PackageError),
    #[error("native plugin package does not declare a library")]
    MissingLibrary,
    #[error("unsafe native library path in plugin package: {0}")]
    UnsafeLibraryPath(String),
    #[error("native library is missing: {0}")]
    MissingNativeLibrary(PathBuf),
    #[error("native plugin package id '{package_id}' does not match library id '{library_id}'")]
    IdentityMismatch {
        package_id: String,
        library_id: String,
    },
    #[error(transparent)]
    Runtime(#[from] rcpl_runtime::Error),
}

/// Bridges RCPL callbacks into RustCraft's IDE event bus.
///
/// Plugin code is native code and runs in-process with the IDE's privileges;
/// this adapter is event routing, not a security sandbox.
pub struct RustCraftHostAdapter {
    events: broadcast::Sender<IdeEvent>,
    services: RwLock<HashMap<String, Arc<dyn NativeServiceProvider>>>,
    acquired: Mutex<HashMap<usize, Vec<Arc<dyn NativeServiceProvider>>>>,
}

/// RustCraft-defined service provider exposed through the RCPL host-service
/// callback.
///
/// The plugin ABI uses opaque pointers, so a service provider owns the
/// concrete C-compatible service table and all data reachable from it.
///
/// # Safety
///
/// `acquire` must return a valid opaque service handle that the requesting
/// plugin can interpret according to the documented RustCraft service ABI.
/// The handle must stay valid until one matching `release` call. Both
/// operations may be invoked from plugin threads concurrently.
pub unsafe trait NativeServiceProvider: Send + Sync + 'static {
    /// Stable service lookup name.
    fn name(&self) -> &str;

    /// Acquire one opaque service handle.
    fn acquire(&self) -> Result<NonNull<c_void>, String>;

    /// Release a handle returned by `acquire`.
    ///
    /// # Safety
    ///
    /// `handle` must be a live handle previously returned by this provider and
    /// must not have been released already.
    unsafe fn release(&self, handle: NonNull<c_void>);
}

impl RustCraftHostAdapter {
    /// Create an adapter that publishes plugin activity on RustCraft's event
    /// bus. Events are best-effort, matching the IDE's broadcast semantics.
    pub fn new(events: broadcast::Sender<IdeEvent>) -> Self {
        Self {
            events,
            services: RwLock::new(HashMap::new()),
            acquired: Mutex::new(HashMap::new()),
        }
    }

    /// Register a RustCraft-owned native service. Service names are unique
    /// within this adapter and become visible to all native plugins hosted by
    /// it.
    pub fn register_service(
        &self,
        provider: Arc<dyn NativeServiceProvider>,
    ) -> Result<(), NativePluginError> {
        let name = provider.name().to_owned();
        let mut services = self.services.write().expect("service registry poisoned");
        if services.contains_key(&name) {
            return Err(NativePluginError::DuplicateService(name));
        }
        services.insert(name, provider);
        Ok(())
    }

    fn publish(&self, kind: AgentActivityKind, summary: String, detail: Option<String>) {
        self.publish_for(AgentId::external("rustcraft-plugin"), kind, summary, detail);
    }

    fn publish_for(
        &self,
        agent: AgentId,
        kind: AgentActivityKind,
        summary: String,
        detail: Option<String>,
    ) {
        let mut activity = AgentActivity::new(agent, kind, summary);
        if let Some(detail) = detail {
            activity = activity.with_detail(detail);
        }
        let _ = self.events.send(IdeEvent::AgentActivity(activity));
    }
}

impl HostServices for RustCraftHostAdapter {
    fn log(&self, level: LogLevel, message: &str) {
        let kind = if matches!(level, LogLevel::Error | LogLevel::Warn) {
            AgentActivityKind::Error
        } else {
            AgentActivityKind::CommandExecuted
        };
        self.publish(
            kind,
            format!("Plugin log ({level:?})"),
            Some(message.to_owned()),
        );
    }

    fn event(&self, event: &PluginEvent) {
        let plugin = event.context().plugin_id();
        let mut detail = format!(
            "{} ({})",
            event.kind(),
            event.context().library_path().display()
        );
        if let Some(failure) = event.failure() {
            detail.push_str(&format!(": {}", failure.message()));
        }
        self.publish(
            if event.failure().is_some() {
                AgentActivityKind::Error
            } else {
                AgentActivityKind::CommandExecuted
            },
            format!("Plugin {plugin}: {}", event.kind()),
            Some(detail),
        );
    }

    fn plugin_event(&self, event: &str, payload: &str) {
        self.publish(
            AgentActivityKind::CommandExecuted,
            format!("Plugin event: {event}"),
            Some(payload.to_owned()),
        );
    }

    fn plugin_event_from(&self, context: &rcpl_runtime::PluginContext, event: &str, payload: &str) {
        self.publish_for(
            AgentId::external(context.plugin_id().to_string()),
            AgentActivityKind::CommandExecuted,
            format!("Plugin event: {event}"),
            Some(format!(
                "plugin={} path={} payload={payload}",
                context.plugin_id(),
                context.library_path().display()
            )),
        );
    }

    fn acquire_service(&self, name: &str) -> Result<*mut c_void, HostServiceError> {
        let provider = self
            .services
            .read()
            .expect("service registry poisoned")
            .get(name)
            .cloned()
            .ok_or_else(HostServiceError::not_supported)?;
        let handle = provider
            .acquire()
            .map_err(|_| HostServiceError::not_supported())?;
        let address = handle.as_ptr() as usize;
        self.acquired
            .lock()
            .expect("acquired-service registry poisoned")
            .entry(address)
            .or_default()
            .push(provider);
        Ok(handle.as_ptr())
    }

    fn release_service(&self, service: *mut c_void) {
        let address = service as usize;
        let provider = {
            let mut acquired = self
                .acquired
                .lock()
                .expect("acquired-service registry poisoned");
            let (provider, empty) = acquired
                .get_mut(&address)
                .map(|providers| {
                    let provider = providers.pop();
                    (provider, providers.is_empty())
                })
                .unwrap_or((None, false));
            if empty {
                acquired.remove(&address);
            }
            provider
        };
        if let (Some(provider), Some(handle)) = (provider, NonNull::new(service)) {
            // SAFETY: this exact handle was returned by this provider through
            // acquire_service and is removed from the outstanding set once.
            unsafe { provider.release(handle) };
        }
    }
}

/// RCPL lifecycle manager for native libraries packaged in RustCraft `.rcpx`
/// packages.
///
/// Registering a package only inspects its library. Call [`activate`](Self::activate)
/// after RustCraft's capability/consent policy has approved the manifest.
pub struct NativePluginHost {
    manager: PluginManager,
    adapter: Arc<RustCraftHostAdapter>,
    extracted: Vec<PathBuf>,
    manifests: BTreeMap<PluginId, crate::PluginManifest>,
}

impl NativePluginHost {
    /// Create a native host that reports lifecycle and plugin events through
    /// RustCraft's event bus.
    pub fn new(events: broadcast::Sender<IdeEvent>) -> Self {
        let adapter = Arc::new(RustCraftHostAdapter::new(events));
        Self {
            manager: PluginManager::builder()
                .host_services(adapter.clone())
                .build(),
            adapter,
            extracted: Vec::new(),
            manifests: BTreeMap::new(),
        }
    }

    /// Register one RustCraft-owned service for native plugins.
    pub fn register_service(
        &self,
        provider: Arc<dyn NativeServiceProvider>,
    ) -> Result<(), NativePluginError> {
        self.adapter.register_service(provider)
    }

    /// Extract and register a native plugin package without activating it.
    ///
    /// The caller must enforce RustCraft manifest capabilities and user
    /// approval before activation. `install_root` should be an application-
    /// owned plugin directory, not a project-controlled temporary directory.
    pub fn register_package(
        &mut self,
        archive: &Path,
        install_root: &Path,
    ) -> Result<PluginId, NativePluginError> {
        let manifest = package::read_manifest(archive)?;
        if manifest.api_version > crate::API_VERSION {
            return Err(NativePluginError::IncompatibleApi {
                package: manifest.api_version,
                supported: crate::API_VERSION,
            });
        }
        let library = manifest
            .library
            .as_deref()
            .ok_or(NativePluginError::MissingLibrary)?;
        let relative = safe_library_path(library)?;

        std::fs::create_dir_all(install_root).map_err(PackageError::from)?;
        let extracted_root = package::extract_package(archive, install_root)?;
        let library_path = extracted_root.join(relative);
        let canonical_root = extracted_root.canonicalize().map_err(PackageError::from)?;
        let canonical_library = library_path
            .canonicalize()
            .map_err(|_| NativePluginError::MissingNativeLibrary(library_path.clone()))?;
        if !canonical_library.starts_with(&canonical_root) || !canonical_library.is_file() {
            return Err(NativePluginError::UnsafeLibraryPath(library.to_owned()));
        }

        let id = self.manager.register_library(&canonical_library)?;
        if id.as_str() != manifest.id {
            return Err(NativePluginError::IdentityMismatch {
                package_id: manifest.id,
                library_id: id.to_string(),
            });
        }
        self.extracted.push(extracted_root);
        self.manifests.insert(id.clone(), manifest);
        Ok(id)
    }

    /// Activate a registered native plugin after RustCraft has approved its
    /// requested capabilities. The granted set must contain every capability
    /// declared by the plugin descriptor.
    pub fn activate(
        &mut self,
        id: &PluginId,
        approved_capabilities: &BTreeSet<String>,
    ) -> Result<Vec<PluginId>, NativePluginError> {
        let record = self
            .manager
            .plugins()
            .find(|record| record.metadata().id == *id)
            .ok_or_else(|| NativePluginError::NotRegistered(id.to_string()))?;
        let mut requested = record.metadata().capabilities.clone();
        if let Some(manifest) = self.manifests.get(id) {
            requested.extend(manifest.capabilities.iter().cloned());
        }
        let missing = requested
            .difference(approved_capabilities)
            .cloned()
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            return Err(NativePluginError::CapabilitiesNotApproved(missing));
        }
        Ok(self.manager.activate(id)?)
    }

    /// Activate a registered plugin after checking its requested capabilities
    /// against the IDE's permission rules.
    ///
    /// This is the sandbox gate: a capability is granted only when it maps to
    /// a known IDE capability whose rule is `Allow`. Unknown names or rules
    /// that still need consent fail closed with
    /// [`NativePluginError::CapabilitiesNotApproved`].
    pub fn activate_with_policy(
        &mut self,
        id: &PluginId,
        permissions: &rustcraft_core::permissions::PermissionManager,
    ) -> Result<Vec<PluginId>, NativePluginError> {
        let record = self
            .manager
            .plugins()
            .find(|record| record.metadata().id == *id)
            .ok_or_else(|| NativePluginError::NotRegistered(id.to_string()))?;
        let mut requested = record.metadata().capabilities.clone();
        if let Some(manifest) = self.manifests.get(id) {
            requested.extend(manifest.capabilities.iter().cloned());
        }
        let approved = crate::sandbox::approved_capabilities(permissions, &requested)
            .map_err(NativePluginError::CapabilitiesNotApproved)?;
        self.activate(id, &approved)
    }

    /// Shut down native plugins in dependency-safe order.
    pub fn shutdown(&mut self) -> rcpl_runtime::ShutdownReport {
        self.manager.shutdown_all()
    }

    /// Access RCPL records for host-side diagnostics and management UI.
    pub fn manager(&self) -> &PluginManager {
        &self.manager
    }

    /// RustCraft-owned package metadata for a registered plugin. This is kept
    /// separate from the RCPL ABI descriptor and remains authoritative for
    /// RustCraft presentation and package policy.
    pub fn package_manifest(&self, id: &PluginId) -> Option<&crate::PluginManifest> {
        self.manifests.get(id)
    }
}

fn safe_library_path(raw: &str) -> Result<PathBuf, NativePluginError> {
    let normalized = raw.replace('\\', "/");
    let mut path = PathBuf::new();
    for component in Path::new(&normalized).components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(NativePluginError::UnsafeLibraryPath(raw.to_owned()));
            }
        }
    }
    if path.as_os_str().is_empty() {
        return Err(NativePluginError::UnsafeLibraryPath(raw.to_owned()));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_library_path_rejects_archive_escape_paths() {
        assert!(safe_library_path("bin/plugin.dll").is_ok());
        assert!(safe_library_path("../plugin.dll").is_err());
        assert!(safe_library_path("C:\\plugin.dll").is_err());
        assert!(safe_library_path("/plugin.dll").is_err());
    }

    #[tokio::test]
    async fn host_adapter_routes_native_logs_to_ide_activity() {
        let (events, mut receiver) = broadcast::channel(8);
        let adapter = RustCraftHostAdapter::new(events);
        adapter.log(LogLevel::Info, "started");

        match receiver.recv().await.unwrap() {
            IdeEvent::AgentActivity(activity) => {
                assert_eq!(activity.summary, "Plugin log (Info)");
                assert_eq!(activity.detail.as_deref(), Some("started"));
            }
            _ => panic!("expected plugin activity"),
        }
    }

    #[test]
    fn host_adapter_pairs_native_service_acquire_and_release() {
        struct Service {
            releases: Arc<std::sync::atomic::AtomicUsize>,
        }

        unsafe impl NativeServiceProvider for Service {
            fn name(&self) -> &str {
                "rustcraft.test.v1"
            }

            fn acquire(&self) -> Result<NonNull<c_void>, String> {
                NonNull::new(Box::into_raw(Box::new(41_u32)).cast())
                    .ok_or_else(|| "allocation failed".to_owned())
            }

            unsafe fn release(&self, handle: NonNull<c_void>) {
                // SAFETY: acquire allocated this exact Box and the adapter
                // invokes release exactly once for each tracked handle.
                unsafe { drop(Box::from_raw(handle.as_ptr().cast::<u32>())) };
                self.releases
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }

        let (events, _) = broadcast::channel(8);
        let adapter = RustCraftHostAdapter::new(events);
        let releases = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        adapter
            .register_service(Arc::new(Service {
                releases: releases.clone(),
            }))
            .unwrap();
        let handle = adapter.acquire_service("rustcraft.test.v1").unwrap();
        assert!(!handle.is_null());
        adapter.release_service(handle);
        assert_eq!(releases.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(adapter.acquire_service("missing").is_err());
    }
}
