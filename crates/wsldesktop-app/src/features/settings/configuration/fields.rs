use wsldesktop_core::{
    configuration::{ConfigDraft, ConfigFormat, WslcSetting},
    error::DomainResult,
};

#[derive(Clone, Copy, Debug)]
pub(super) enum FieldKind {
    Boolean,
    Choice(&'static [&'static str]),
    Text,
    Size,
    PositiveCount,
    NonNegativeNumber,
    SignedTimeout,
    WindowsPath,
    Ipv4,
    Ports,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum FieldKey {
    Ini(&'static str, &'static str),
    Wslc(WslcSetting),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ConfigField {
    pub(super) key: FieldKey,
    pub(super) label: &'static str,
    pub(super) group: &'static str,
    pub(super) kind: FieldKind,
    pub(super) advanced: bool,
    pub(super) experimental: bool,
    pub(super) minimum_wsl: Option<[u32; 3]>,
    pub(super) minimum_windows: Option<u32>,
    pub(super) wsl2_only: bool,
}

impl ConfigField {
    const fn new(key: FieldKey, label: &'static str, group: &'static str, kind: FieldKind) -> Self {
        Self {
            key,
            label,
            group,
            kind,
            advanced: false,
            experimental: false,
            minimum_wsl: None,
            minimum_windows: None,
            wsl2_only: false,
        }
    }
    const fn adv(mut self) -> Self {
        self.advanced = true;
        self
    }
    const fn exp(mut self) -> Self {
        self.advanced = true;
        self.experimental = true;
        self
    }
    const fn since(mut self, version: [u32; 3]) -> Self {
        self.minimum_wsl = Some(version);
        self
    }
    const fn win(mut self, build: u32) -> Self {
        self.minimum_windows = Some(build);
        self
    }
    const fn wsl2(mut self) -> Self {
        self.wsl2_only = true;
        self
    }
    pub(super) fn id(&self) -> String {
        match self.key {
            FieldKey::Ini(section, key) => format!("{section}.{key}"),
            FieldKey::Wslc(setting) => setting.path().into(),
        }
    }
    pub(super) fn value(&self, draft: &ConfigDraft) -> DomainResult<Option<String>> {
        match self.key {
            FieldKey::Ini(section, key) => draft.ini_value(section, key),
            FieldKey::Wslc(setting) => draft
                .wslc_value(setting)
                .map(|value| value.filter(|value| value != "default")),
        }
    }
    pub(super) fn set(&self, draft: &mut ConfigDraft, value: Option<&str>) -> DomainResult<()> {
        match self.key {
            FieldKey::Ini(section, key) => draft.set_ini(section, key, value),
            FieldKey::Wslc(setting) => draft.set_wslc(setting, value),
        }
    }
}

pub(super) fn fields(format: ConfigFormat) -> &'static [ConfigField] {
    match format {
        ConfigFormat::WslConfig => WSL_CONFIG,
        ConfigFormat::WslConf => WSL_CONF,
        ConfigFormat::WslcSettings => WSLC_SETTINGS,
    }
}

macro_rules! ini_fields {
    ($($section:literal . $key:literal => $label:literal @ $group:literal : $kind:expr $(, $mod:ident $(($arg:expr))?)*;)*) => {
        &[$(ConfigField::new(
            FieldKey::Ini($section, $key),
            concat!("config.", $label),
            concat!("config.", $group),
            $kind,
        )$(.$mod($($arg)?))*),*]
    };
}

macro_rules! wslc_fields {
    ($($key:ident => $label:literal @ $group:literal : $kind:expr $(, $mod:ident $(($arg:expr))?)*;)*) => {
        &[$(ConfigField::new(
            FieldKey::Wslc(WslcSetting::$key),
            concat!("config.", $label),
            concat!("config.", $group),
            $kind,
        )$(.$mod($($arg)?))*),*]
    };
}

use FieldKind::*;

const WSL_CONFIG: &[ConfigField] = ini_fields! {
    "wsl2"."memory" => "memory" @ "resources" : Size;
    "wsl2"."processors" => "processors" @ "resources" : PositiveCount;
    "wsl2"."swap" => "swap" @ "resources" : Size;
    "wsl2"."swapFile" => "swap_file" @ "resources" : WindowsPath;
    "wsl2"."defaultVhdSize" => "vhd_size" @ "resources" : Size;
    "wsl2"."networkingMode" => "networking_mode" @ "network" : Choice(&["nat", "mirrored", "none", "consomme"]), win(22621), since([2, 0, 0]);
    "wsl2"."localhostForwarding" => "localhost_forwarding" @ "network" : Boolean;
    "wsl2"."dnsTunneling" => "dns_tunneling" @ "network" : Boolean, win(22621);
    "wsl2"."dnsProxy" => "dns_proxy" @ "network" : Boolean;
    "wsl2"."firewall" => "firewall" @ "network" : Boolean, win(22621);
    "wsl2"."autoProxy" => "auto_proxy" @ "network" : Boolean, win(22621);
    "wsl2"."guiApplications" => "gui_applications" @ "graphics" : Boolean;
    "wsl2"."gpuSupport" => "gpu_support" @ "graphics" : Boolean;
    "wsl2"."nestedVirtualization" => "nested_virtualization" @ "graphics" : Boolean;
    "wsl2"."vmIdleTimeout" => "vm_idle" @ "idle_install" : SignedTimeout;
    "general"."instanceIdleTimeout" => "instance_idle" @ "idle_install" : SignedTimeout, since([2, 5, 4]);
    "general"."distributionInstallPath" => "install_location" @ "idle_install" : WindowsPath, since([2, 4, 0]);
    "experimental"."autoMemoryReclaim" => "memory_reclaim" @ "advanced" : Choice(&["dropCache", "gradual", "disabled"]), exp;
    "experimental"."sparseVhd" => "sparse_vhd" @ "advanced" : Boolean, exp;
    "experimental"."hostAddressLoopback" => "host_address_loopback" @ "advanced" : Boolean, exp, win(22621);
    "experimental"."ignoredPorts" => "ignored_ports" @ "advanced" : Ports, exp, win(22621);
    "experimental"."bestEffortDnsParsing" => "best_effort_dns" @ "advanced" : Boolean, exp, win(22621);
    "experimental"."dnsTunnelingIpAddress" => "dns_address" @ "advanced" : Ipv4, exp, win(22621);
    "experimental"."initialAutoProxyTimeout" => "proxy_timeout" @ "advanced" : NonNegativeNumber, exp, win(22000);
    "wsl2"."safeMode" => "safe_mode" @ "advanced" : Boolean, adv, since([0, 66, 2]), win(22000);
    "wsl2"."kernel" => "kernel" @ "advanced" : WindowsPath, adv;
    "wsl2"."kernelModules" => "kernel_modules" @ "advanced" : WindowsPath, adv;
    "wsl2"."kernelCommandLine" => "kernel_command" @ "advanced" : Text, adv;
    "wsl2"."debugConsole" => "debug_console" @ "advanced" : Boolean, adv, win(22000);
    "wsl2"."earlyBootLogging" => "early_boot_logging" @ "advanced" : Boolean, adv;
    "wsl2"."isolateDistroCgroup" => "isolate_cgroup" @ "advanced" : Boolean, adv, since([2, 9, 8]);
};

const WSL_CONF: &[ConfigField] = ini_fields! {
    "boot"."systemd" => "systemd" @ "boot_user" : Boolean, wsl2, since([0, 67, 6]);
    "user"."default" => "default_user" @ "boot_user" : Text;
    "boot"."command" => "boot_command" @ "boot_user" : Text, win(22000);
    "automount"."enabled" => "automount_enabled" @ "automount" : Boolean;
    "automount"."root" => "automount_root" @ "automount" : Text;
    "automount"."options" => "automount_options" @ "automount" : Text;
    "automount"."mountFsTab" => "mount_fstab" @ "automount" : Boolean;
    "automount"."ldconfig" => "ldconfig" @ "automount" : Boolean, wsl2;
    "network"."generateHosts" => "generate_hosts" @ "network" : Boolean;
    "network"."generateResolvConf" => "generate_resolv" @ "network" : Boolean;
    "network"."hostname" => "hostname" @ "network" : Text;
    "interop"."enabled" => "interop_enabled" @ "interop" : Boolean;
    "interop"."appendWindowsPath" => "append_windows_path" @ "interop" : Boolean;
    "gpu"."enabled" => "gpu_enabled" @ "gpu_time" : Boolean, wsl2;
    "time"."useWindowsTimezone" => "windows_timezone" @ "gpu_time" : Boolean;
    "boot"."initTimeout" => "init_timeout" @ "advanced" : NonNegativeNumber, adv;
    "boot"."protectBinfmt" => "protect_binfmt" @ "advanced" : Boolean, adv;
    "automount"."cgroups" => "cgroups" @ "advanced" : Choice(&["v2", "v1"]), adv, wsl2, since([2, 6, 2]);
    "gpu"."appendLibPath" => "append_lib_path" @ "advanced" : Boolean, adv, wsl2;
};

const WSLC_SETTINGS: &[ConfigField] = wslc_fields! {
    CpuCount => "processors" @ "session_resources" : PositiveCount;
    MemorySize => "memory_swap" @ "session_resources" : Size;
    MaxStorageSize => "max_storage" @ "session_resources" : Size;
    StoragePath => "storage_path" @ "storage_credentials" : WindowsPath;
    CredentialStore => "credential_store" @ "storage_credentials" : Choice(&["wincred", "file"]);
    DefaultBindingAddress => "binding_address" @ "network_idle" : Ipv4;
    HostLoopback => "host_loopback" @ "network_idle" : Text;
    IdleTimeout => "session_idle" @ "network_idle" : PositiveCount;
    NetworkingMode => "networking_mode" @ "advanced" : Choice(&["consomme", "nat", "none"]), adv;
    HostFileShareMode => "file_share_mode" @ "advanced" : Choice(&["virtiofs", "plan9"]), adv;
    DnsTunneling => "dns_tunneling" @ "advanced" : Boolean, adv;
    PortRelay => "port_relay" @ "advanced" : Choice(&["virtionet", "wslrelay"]), adv;
};
