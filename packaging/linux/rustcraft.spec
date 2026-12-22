Name: rustcraft
Version: __VERSION__
Release: 1%{?dist}
Summary: Rust IDE with AI agent integration
License: MIT OR Apache-2.0
BuildArch: x86_64
Source0: rustcraft
Source1: rustcraft.desktop
Source2: app-icon.png

%description
RustCraft is a Rust IDE inspired by VS Code, with a permission-gated AI
agent, Cargo tooling, a debugger, a plugin system and an integrated terminal.

%install
mkdir -p %{buildroot}/usr/bin
mkdir -p %{buildroot}/usr/share/applications
mkdir -p %{buildroot}/usr/share/icons/hicolor/256x256/apps
install -m755 %{SOURCE0} %{buildroot}/usr/bin/rustcraft
install -m644 %{SOURCE1} %{buildroot}/usr/share/applications/rustcraft.desktop
install -m644 %{SOURCE2} %{buildroot}/usr/share/icons/hicolor/256x256/apps/rustcraft.png

%files
/usr/bin/rustcraft
/usr/share/applications/rustcraft.desktop
/usr/share/icons/hicolor/256x256/apps/rustcraft.png
