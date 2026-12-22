//! Plugin API for RustCraft.
//!
//! A plugin is a `.rcpx` package (see [`package`]): a ZIP container with a
//! `plugin.ron` manifest describing who the plugin is, which API version it
//! targets and which capabilities it requests, plus its assets and native
//! code.
//!
//! Plugins extend the IDE through [`Plugin::register`], which receives a
//! [`PluginRegistrar`] to add tools and subscribe to IDE events. Contributed
//! tools are ordinary [`IdeTool`]s: they run through the same [`ToolContext`],
//! respect the same permission rules and stay in the same project sandbox as
//! the built-in tools.
//!
//! Native `.rcpx` libraries can be run by the RCPL-backed
//! [`NativePluginHost`]. RustCraft's host adapter routes RCPL logs and plugin
//! events onto the IDE activity bus. Hosts must approve package capabilities
//! before calling [`PluginHost::activate_native`]; native code runs in-process
//! and is not sandboxed.
//!
//! [`ToolContext`]: rustcraft_core::tools::ToolContext

use std::{collections::BTreeSet, sync::Arc};

use rcpl_runtime::PluginId;
use rustcraft_core::{
    events::IdeEvent,
    tools::{IdeTool, ToolRegistry},
};
use tokio::sync::broadcast;

mod native;
pub mod discovery;
pub mod package;
pub mod sandbox;

pub use discovery::{Discovery, InstalledPackage, discover};
pub use native::{
    NativePluginError, NativePluginHost, NativeServiceProvider, RustCraftHostAdapter,
};
pub use sandbox::{approved_capabilities, ide_capability};

pub use package::{
    FORMAT_NAME, FORMAT_VERSION, MANIFEST_NAME, PLUGIN_EXTENSION, PackageError, PluginManifest,
};

/// Plugin API version implemented by this RustCraft.
///
/// Plugins declare the version they were built against; newer plugins are
/// refused instead of being loaded with missing entry points.
pub const API_VERSION: u32 = 1;

/// Errors from plugin registration and packages.
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("plugin '{0}' targets API version {1}; this RustCraft supports {2}")]
    IncompatibleApi(String, u32, u32),
    #[error(transparent)]
    Package(#[from] PackageError),
    #[error(transparent)]
    Native(#[from] NativePluginError),
}

/// A plugin compiled into or loaded by RustCraft.
pub trait Plugin: Send + Sync {
    /// Identity, version and requested capabilities.
    fn manifest(&self) -> PluginManifest;
    /// Contribute tools and subscribe to events.
    fn register(&self, registrar: &mut PluginRegistrar);
}

/// What a plugin can add during registration.
pub struct PluginRegistrar {
    tools: Vec<Arc<dyn IdeTool>>,
    events: broadcast::Sender<IdeEvent>,
}

impl PluginRegistrar {
    fn new(events: broadcast::Sender<IdeEvent>) -> Self {
        Self {
            tools: Vec::new(),
            events,
        }
    }

    /// Contribute a tool to the IDE (and to every agent it serves).
    pub fn tool(&mut self, tool: Arc<dyn IdeTool>) {
        self.tools.push(tool);
    }

    /// Listen to IDE events (agent activity, build results, project changes).
    pub fn subscribe(&self) -> broadcast::Receiver<IdeEvent> {
        self.events.subscribe()
    }
}

/// One registered plugin.
#[derive(Clone, Debug)]
pub struct PluginRecord {
    pub manifest: PluginManifest,
}

/// Loaded plugins and the tools they contributed.
#[derive(Default)]
pub struct PluginHost {
    plugins: Vec<PluginRecord>,
    tools: ToolRegistry,
    native: Option<NativePluginHost>,
}

impl PluginHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Validate `plugin` against the API version, register it and add its
    /// tools to the host registry.
    pub fn register(
        &mut self,
        plugin: &dyn Plugin,
        events: broadcast::Sender<IdeEvent>,
    ) -> Result<(), PluginError> {
        let manifest = plugin.manifest();
        manifest.validate()?;
        if manifest.api_version > API_VERSION {
            return Err(PluginError::IncompatibleApi(
                manifest.name.clone(),
                manifest.api_version,
                API_VERSION,
            ));
        }
        let mut registrar = PluginRegistrar::new(events);
        plugin.register(&mut registrar);
        for tool in registrar.tools {
            self.tools.register(tool);
        }
        self.plugins.push(PluginRecord { manifest });
        Ok(())
    }

    /// Registered plugins, in registration order.
    pub fn plugins(&self) -> &[PluginRecord] {
        &self.plugins
    }

    /// Tools contributed by plugins.
    pub fn tools(&self) -> &ToolRegistry {
        &self.tools
    }

    /// Extract and register a native `.rcpx` package through the RCPL host
    /// adapter. Registration does not execute the library.
    pub fn register_native_package(
        &mut self,
        archive: &std::path::Path,
        install_root: &std::path::Path,
        events: broadcast::Sender<IdeEvent>,
    ) -> Result<PluginId, PluginError> {
        let host = self
            .native
            .get_or_insert_with(|| NativePluginHost::new(events));
        Ok(host.register_package(archive, install_root)?)
    }

    /// Initialize RCPL with one RustCraft-defined native service provider.
    ///
    /// Call this before registering native packages if plugins need the
    /// service. Additional providers can be registered with the same method.
    pub fn register_native_service(
        &mut self,
        events: broadcast::Sender<IdeEvent>,
        provider: Arc<dyn NativeServiceProvider>,
    ) -> Result<(), PluginError> {
        let host = self
            .native
            .get_or_insert_with(|| NativePluginHost::new(events));
        host.register_service(provider)?;
        Ok(())
    }

    /// Activate a registered native plugin after the host has approved its
    /// manifest capabilities and user consent.
    pub fn activate_native(
        &mut self,
        id: &PluginId,
        approved_capabilities: &BTreeSet<String>,
    ) -> Result<Vec<PluginId>, PluginError> {
        let host = self
            .native
            .as_mut()
            .ok_or_else(|| PluginError::Native(NativePluginError::HostNotInitialized))?;
        Ok(host.activate(id, approved_capabilities)?)
    }

    /// Stop and unload native plugins, if a native package was registered.
    pub fn shutdown_native(&mut self) -> Option<rcpl_runtime::ShutdownReport> {
        self.native.as_mut().map(NativePluginHost::shutdown)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use rustcraft_core::{
        events::IdeEvent,
        tools::{BoxFuture, ToolContext, ToolError, ToolOutput},
    };
    use serde_json::{Value, json};

    use super::*;

    struct EchoTool;

    impl IdeTool for EchoTool {
        fn name(&self) -> &str {
            "echo"
        }

        fn description(&self) -> &str {
            "Echo the input back."
        }

        fn input_schema(&self) -> Value {
            json!({ "type": "object" })
        }

        fn call<'a>(
            &'a self,
            _ctx: &'a ToolContext,
            input: Value,
        ) -> BoxFuture<'a, Result<ToolOutput, ToolError>> {
            Box::pin(async move { Ok(ToolOutput::text(input.to_string())) })
        }
    }

    struct TestPlugin {
        api_version: u32,
    }

    impl Plugin for TestPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                format: FORMAT_NAME.into(),
                version: FORMAT_VERSION,
                api_version: self.api_version,
                id: "com.example.echo".into(),
                name: "Echo".into(),
                plugin_version: "0.1.0".into(),
                description: String::new(),
                capabilities: Vec::new(),
                library: None,
            }
        }

        fn register(&self, registrar: &mut PluginRegistrar) {
            registrar.tool(Arc::new(EchoTool));
        }
    }

    #[test]
    fn registration_collects_tools() {
        let (events, _) = broadcast::channel(8);
        let mut host = PluginHost::new();
        host.register(
            &TestPlugin {
                api_version: API_VERSION,
            },
            events,
        )
        .unwrap();

        assert_eq!(host.plugins().len(), 1);
        assert_eq!(host.plugins()[0].manifest.name, "Echo");
        assert!(host.tools().get("echo").is_some());
    }

    #[test]
    fn newer_api_versions_are_refused() {
        let (events, _) = broadcast::channel(8);
        let mut host = PluginHost::new();
        let result = host.register(
            &TestPlugin {
                api_version: API_VERSION + 1,
            },
            events,
        );
        assert!(matches!(result, Err(PluginError::IncompatibleApi(..))));
        assert!(host.plugins().is_empty());
        assert!(host.tools().is_empty());
    }

    #[tokio::test]
    async fn plugins_can_subscribe_to_ide_events() {
        struct ListeningPlugin {
            receiver: Arc<Mutex<Option<broadcast::Receiver<IdeEvent>>>>,
        }

        impl Plugin for ListeningPlugin {
            fn manifest(&self) -> PluginManifest {
                TestPlugin {
                    api_version: API_VERSION,
                }
                .manifest()
            }

            fn register(&self, registrar: &mut PluginRegistrar) {
                *self.receiver.lock().unwrap() = Some(registrar.subscribe());
            }
        }

        let (events, _) = broadcast::channel(8);
        let receiver = Arc::new(Mutex::new(None));
        let mut host = PluginHost::new();
        host.register(
            &ListeningPlugin {
                receiver: receiver.clone(),
            },
            events.clone(),
        )
        .unwrap();

        let mut receiver = receiver.lock().unwrap().take().unwrap();
        events.send(IdeEvent::ProjectClosed).unwrap();
        assert!(matches!(
            receiver.recv().await.unwrap(),
            IdeEvent::ProjectClosed
        ));
    }
}
