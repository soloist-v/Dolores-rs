use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(about = "Dolores repository tasks", version)]
pub struct Cli {
    #[command(subcommand)]
    pub task: Task,
}

#[derive(Subcommand)]
pub enum Task {
    /// Build Sidecar frontend, native application and packages into dist/
    Build(BuildArgs),
    /// Build the Rust browser MCP host, WASM extensions and signed CRX packages into dist/
    Browser(BrowserArgs),
    /// Prepare bundled Python 3.13, uv and latest stable Node.js without building the app
    Runtimes(RuntimeArgs),
}

#[derive(Args)]
pub struct RuntimeArgs {
    #[arg(long)] pub target: Option<String>,
    #[arg(long)] pub debug: bool,
    #[arg(long)] pub offline: bool,
    #[arg(long)] pub dry_run: bool,
    #[arg(long)] pub refresh: bool,
    #[arg(long)] pub container: Option<String>,
}

#[derive(Args)]
pub struct BrowserArgs {
    /// Rust host target triple; defaults to the current host
    #[arg(long)]
    pub target: Option<String>,
    #[arg(long)]
    pub debug: bool,
    #[arg(long)]
    pub offline: bool,
    #[arg(long)]
    pub skip_install: bool,
    #[arg(long)]
    pub dry_run: bool,
    #[arg(long, value_name = "NAME")]
    pub container: Option<String>,
    #[arg(short = 'j', long, value_parser = clap::value_parser!(u16).range(1..))]
    pub jobs: Option<u16>,
}

#[derive(Args)]
pub struct BuildArgs {
    #[arg(value_enum)]
    pub platform: Platform,

    /// Rust target triple (defaults to native Linux, Windows x64 or Android ARM64)
    #[arg(long)]
    pub target: Option<String>,

    /// Build debug binaries with embedded frontend assets
    #[arg(long)]
    pub debug: bool,

    /// Package formats (defaults: linux=appimage, windows=nsis, android=apk)
    #[arg(long, value_enum, value_delimiter = ',', conflicts_with = "no_bundle")]
    pub bundles: Vec<Bundle>,

    /// Build the desktop executable and browser extensions without an OS installer
    #[arg(long)]
    pub no_bundle: bool,

    /// Run build commands inside an existing Distrobox container
    #[arg(long, value_name = "NAME")]
    pub container: Option<String>,

    /// Print commands and output paths without running commands or modifying files
    #[arg(long)]
    pub dry_run: bool,

    /// Use npm/Cargo offline mode (platform tools and SDKs must already be cached)
    #[arg(long)]
    pub offline: bool,

    /// Reuse installed node_modules instead of running npm ci
    #[arg(long)]
    pub skip_install: bool,

    /// Reuse apps/sidecar/dist instead of rebuilding the frontend
    #[arg(long)]
    pub skip_frontend: bool,

    /// Limit parallel Rust compilation jobs
    #[arg(short = 'j', long, value_parser = clap::value_parser!(u16).range(1..))]
    pub jobs: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Platform {
    Linux,
    #[value(alias = "win")]
    Windows,
    Android,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Bundle {
    Appimage,
    Deb,
    Rpm,
    Nsis,
    Msi,
    Apk,
    Aab,
}

impl Bundle {
    pub fn name(self) -> &'static str {
        match self {
            Self::Appimage => "appimage",
            Self::Deb => "deb",
            Self::Rpm => "rpm",
            Self::Nsis => "nsis",
            Self::Msi => "msi",
            Self::Apk => "apk",
            Self::Aab => "aab",
        }
    }
}
