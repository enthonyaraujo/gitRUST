%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
%global clamp_mtime_to_source_date_epoch 1
%global use_source_date_epoch_as_buildtime 1
%define _buildhost reproducible
%define _binary_payload w6.gzdio
%define _source_payload w6.gzdio

Name:           gitrust
Version:        %{gitrust_rpm_version}
Release:        %{gitrust_rpm_release}
Summary:        Native Rust desktop Git client

License:        MIT
URL:            https://github.com/enthonyaraujo/gitRUST
ExclusiveArch:  x86_64

Requires:       git-core >= 2.45.0
Recommends:     libwayland-client
Recommends:     libxkbcommon
Recommends:     vulkan-loader
Recommends:     mesa-vulkan-drivers
Recommends:     xdg-desktop-portal

%description
gitRUST is an independent, free, and open-source native desktop Git client
written in Rust with egui, eframe, and wgpu. It supports Linux Wayland and X11
natively with untrusted-repository isolation, shell-free Git execution, native
OS credential storage, and zero telemetry.

%prep
# Binary and staged assets are assembled reproducibly outside rpmbuild.

%build
# Pre-built stripped release binary is provided via %{gitrust_stage_dir}.

%install
rm -rf %{buildroot}
mkdir -p %{buildroot}%{_bindir}
mkdir -p %{buildroot}%{_datadir}/applications
mkdir -p %{buildroot}%{_datadir}/metainfo
mkdir -p %{buildroot}%{_datadir}/icons/hicolor
mkdir -p %{buildroot}%{_datadir}/licenses/gitrust

install -m 0755 "%{gitrust_stage_dir}/bin/gitrust" %{buildroot}%{_bindir}/gitrust
install -m 0644 "%{gitrust_stage_dir}/share/applications/gitrust.desktop" %{buildroot}%{_datadir}/applications/gitrust.desktop
install -m 0644 "%{gitrust_stage_dir}/share/metainfo/io.github.enthonyaraujo.gitrust.metainfo.xml" %{buildroot}%{_datadir}/metainfo/io.github.enthonyaraujo.gitrust.metainfo.xml
cp -a "%{gitrust_stage_dir}/share/icons/hicolor/." %{buildroot}%{_datadir}/icons/hicolor/
cp -a "%{gitrust_stage_dir}/share/licenses/gitrust/." %{buildroot}%{_datadir}/licenses/gitrust/

%files
%{_bindir}/gitrust
%{_datadir}/applications/gitrust.desktop
%{_datadir}/metainfo/io.github.enthonyaraujo.gitrust.metainfo.xml
%{_datadir}/icons/hicolor/*/apps/gitrust.png
%{_datadir}/icons/hicolor/scalable/apps/gitrust.svg
%license %{_datadir}/licenses/gitrust/

%changelog
* Mon Dec 07 2026 Enthony Araujo de Oliveira <enthonyaraujo01@gmail.com> - 0.1.0~alpha.0-1
- Initial Linux Tier 1 RPM packaging for gitRUST.
