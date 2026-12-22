# RustCraft plugin host boundary

RustCraft owns its plugin API and policy. RCPL is used only as the native
library loader and lifecycle manager; RCPL does not define RustCraft
permissions, service contracts, package metadata, or IDE tools.

## Responsibilities

- `rustcraft-plugin::Plugin` and `PluginRegistrar` define the RustCraft-native
  extension API for tools and IDE event subscriptions.
- `PluginManifest` in `rustcraft-plugin::package` defines RustCraft `.rcpx`
  package identity, version, display metadata, requested capabilities, and the
  relative native library path. It remains separate from the RCPL ABI
  descriptor.
- `NativePluginHost::register_package` validates the RustCraft package format,
  checks the RustCraft API version, safely extracts the package, and registers
  the native library with RCPL. It does not execute the library.
- `NativePluginHost::activate` requires the host's explicit set of approved
  capability names. Approval must include capabilities from both the RustCraft
  package manifest and the RCPL descriptor.
- `RustCraftHostAdapter` routes native plugin logs, lifecycle events, and
  plugin-emitted events onto the IDE activity bus.
- `NativeServiceProvider` and `register_service` define host-owned native
  service lookup by stable service name. Each service's C-compatible table and
  calling convention belong to RustCraft, not RCPL. Providers must keep each
  acquired handle alive until the matching release callback.

Native plugins execute in-process with RustCraft's privileges. Capability
approval is host policy and observability, not an operating-system sandbox.
Only grant capabilities and service handles that the user approved for the
plugin.

## Host lifecycle

1. Create a `PluginHost` or `NativePluginHost` with the IDE event sender.
2. Register RustCraft-owned `NativeServiceProvider` implementations.
3. Read the `.rcpx` manifest, present its metadata and requested capabilities,
   and collect user approval.
4. Register the package only after applying installation-path policy.
5. Pass the approved capability set to `activate_native` / `activate`.
6. Call `shutdown_native` / `shutdown` before the host exits or removes files.

RustCraft's manifest metadata is for package UI and policy. The native ABI
descriptor remains the runtime's source for ABI compatibility and native
lifecycle data; package identity must match the descriptor identity.
