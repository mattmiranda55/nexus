use laravel::config::Section;

/// Nexus's own knobs, for setups the Settings window can't describe.
#[derive(Clone, Section)]
pub struct Nexus {
    /// The PHP binary to use when a project doesn't bring its own.
    #[env("NEXUS_PHP_PATH")]
    pub php_path: Option<String>,

    /// Where smtp4dev's web interface listens.
    #[env("NEXUS_SMTP4DEV_URL", default = "http://127.0.0.1:5000")]
    pub smtp4dev_url: String,

    /// A Mailpit binary to run instead of the one Nexus downloads.
    #[env("NEXUS_MAILPIT_PATH")]
    pub mailpit_path: Option<String>,

    #[env("NEXUS_MAILPIT_HOST", default = "127.0.0.1")]
    pub mailpit_host: String,

    #[env("NEXUS_MAILPIT_SMTP_PORT", default = 1025)]
    pub mailpit_smtp_port: u16,

    #[env("NEXUS_MAILPIT_HTTP_PORT", default = 8025)]
    pub mailpit_http_port: u16,
}
