pub mod collector;
pub mod dump;
pub mod queries;
pub mod schedule;
pub mod sql;
pub mod version;

use std::path::PathBuf;

use anyhow::{Result, bail};
use mysql_async::{Opts, OptsBuilder, PoolConstraints, PoolOpts, SslOpts};
use serde::{Deserialize, Serialize};

/// How the connection uses TLS, after the `mysql --ssl-mode` values.
///
/// There is deliberately no `PREFERRED`: falling back to plaintext without a
/// word is exactly what `REQUIRE SSL` / `require_secure_transport` exist to
/// stop. There is no `VERIFY_IDENTITY` yet either: servers here are reached by
/// IP with auto-generated certificates, which can never pass a name check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SslMode {
    /// Plaintext.
    #[default]
    Disabled,
    /// Encrypted; the server certificate is not checked. Enough for an
    /// account with `REQUIRE SSL` and for MySQL's auto-generated certificates.
    Required,
    /// Encrypted, and the certificate must chain to a trusted CA: the CA file
    /// if one is given, otherwise the OS trust store. Host name not checked.
    VerifyCa,
}

impl SslMode {
    pub const ALL: [SslMode; 3] = [SslMode::Disabled, SslMode::Required, SslMode::VerifyCa];

    pub fn label(self) -> &'static str {
        match self {
            SslMode::Disabled => "Disabled",
            SslMode::Required => "Required",
            SslMode::VerifyCa => "Verify CA",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            SslMode::Disabled => "Plaintext. Fails against an account with REQUIRE SSL.",
            SslMode::Required => {
                "Encrypted. The server certificate is not checked, so this works with \
                 MySQL's auto-generated certificates."
            }
            SslMode::VerifyCa => {
                "Encrypted, and the server certificate must chain to the CA file \
                 (e.g. the server's ca.pem) or to a CA Windows already trusts. \
                 The host name is not checked."
            }
        }
    }

    pub fn uses_tls(self) -> bool {
        self != SslMode::Disabled
    }
}

/// Lenient: an unknown value (say, a mode a newer build added) reads as
/// `Required` — still encrypted, and never able to make the profile file
/// unreadable.
impl<'de> Deserialize<'de> for SslMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Ok(match v.as_str() {
            Some("disabled") => SslMode::Disabled,
            Some("verify_ca") => SslMode::VerifyCa,
            _ => SslMode::Required,
        })
    }
}

/// A saved connection target. Password is kept in memory only.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "ConnConfigFile", into = "ConnConfigFile")]
pub struct ConnConfig {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Never serialized: `ConnConfigFile` has no password field.
    pub password: String,
    pub database: Option<String>,
    pub ssl_mode: SslMode,
    /// CA certificate (PEM or DER) for `VerifyCa`. Empty = OS trust store.
    pub ssl_ca: String,
    /// Poll interval in milliseconds.
    pub interval_ms: u64,
    /// Upper bound on pooled connections. A monitor must not be the reason a
    /// busy server runs out of them.
    pub max_connections: usize,
}

fn default_max_connections() -> usize {
    3
}

fn default_interval_ms() -> u64 {
    1000
}

/// On-disk shape of `ConnConfig`.
///
/// Profiles written before SSL modes have only `use_tls` (+ `tls_skip_verify`,
/// which was always true and had no UI); `use_tls` alone decides their mode,
/// so they keep exactly the behaviour they had. Both old fields are still
/// written, so an older build can read the file back.
#[derive(Serialize, Deserialize)]
struct ConnConfigFile {
    name: String,
    host: String,
    port: u16,
    user: String,
    #[serde(default)]
    database: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssl_mode: Option<SslMode>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    ssl_ca: String,
    #[serde(default)]
    use_tls: bool,
    #[serde(default = "default_true")]
    tls_skip_verify: bool,
    #[serde(default = "default_interval_ms")]
    interval_ms: u64,
    #[serde(default = "default_max_connections")]
    max_connections: usize,
}

fn default_true() -> bool {
    true
}

impl From<ConnConfigFile> for ConnConfig {
    fn from(f: ConnConfigFile) -> Self {
        let ssl_mode = f.ssl_mode.unwrap_or(if f.use_tls {
            SslMode::Required
        } else {
            SslMode::Disabled
        });
        Self {
            name: f.name,
            host: f.host,
            port: f.port,
            user: f.user,
            password: String::new(),
            database: f.database,
            ssl_mode,
            ssl_ca: f.ssl_ca,
            interval_ms: f.interval_ms,
            max_connections: f.max_connections,
        }
    }
}

impl From<ConnConfig> for ConnConfigFile {
    fn from(c: ConnConfig) -> Self {
        Self {
            name: c.name,
            host: c.host,
            port: c.port,
            user: c.user,
            database: c.database,
            ssl_mode: Some(c.ssl_mode),
            ssl_ca: c.ssl_ca,
            use_tls: c.ssl_mode.uses_tls(),
            tls_skip_verify: c.ssl_mode != SslMode::VerifyCa,
            interval_ms: c.interval_ms,
            max_connections: c.max_connections,
        }
    }
}

impl Default for ConnConfig {
    fn default() -> Self {
        Self {
            name: "local".into(),
            host: "127.0.0.1".into(),
            port: 3306,
            user: "root".into(),
            password: String::new(),
            database: None,
            ssl_mode: SslMode::Disabled,
            ssl_ca: String::new(),
            interval_ms: default_interval_ms(),
            max_connections: default_max_connections(),
        }
    }
}

impl ConnConfig {
    /// Checks what `to_opts` cannot report: a CA file that is not there would
    /// otherwise surface as a bare I/O error from inside the TLS handshake.
    pub fn validate(&self) -> Result<()> {
        if self.ssl_mode == SslMode::VerifyCa && !self.ssl_ca.trim().is_empty() {
            let path = PathBuf::from(self.ssl_ca.trim());
            if !path.is_file() {
                bail!("CA file not found: {}", path.display());
            }
        }
        Ok(())
    }

    fn ssl_opts(&self) -> Option<SslOpts> {
        let base = SslOpts::default();
        match self.ssl_mode {
            SslMode::Disabled => None,
            SslMode::Required => Some(
                base.with_danger_accept_invalid_certs(true)
                    .with_danger_skip_domain_validation(true),
            ),
            SslMode::VerifyCa => {
                let mut o = base
                    .with_danger_accept_invalid_certs(false)
                    .with_danger_skip_domain_validation(true);
                let ca = self.ssl_ca.trim();
                if !ca.is_empty() {
                    o = o.with_root_certs(vec![PathBuf::from(ca).into()]);
                }
                Some(o)
            }
        }
    }

    pub fn to_opts(&self) -> Opts {
        let b = OptsBuilder::default()
            .ip_or_hostname(self.host.clone())
            .tcp_port(self.port)
            .user(Some(self.user.clone()))
            .pass(Some(self.password.clone()))
            .db_name(self.database.clone())
            // A monitor issues the same handful of statements forever; the
            // server-side prepared-statement cache buys nothing here.
            .stmt_cache_size(0)
            .prefer_socket(false)
            // Keep one warm connection and cap the rest: the sampler, the
            // console and the browser share this pool, and an unbounded one
            // would let a slow server accumulate connections on every tick.
            .pool_opts(
                PoolOpts::default().with_constraints(
                    PoolConstraints::new(1, self.max_connections.clamp(1, 16))
                        .unwrap_or_else(|| PoolConstraints::new(1, 3).expect("valid constraints")),
                ),
            );

        Opts::from(b.ssl_opts(self.ssl_opts()))
    }

    pub fn label(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }
}

/// An error chain as one line, without repeats. mysql_async's messages embed
/// their cause, so `{:#}` prints a TLS failure four times over; a layer whose
/// text an outer layer already contains is dropped.
pub fn error_text(err: &anyhow::Error) -> String {
    let mut kept: Vec<String> = Vec::new();
    for layer in err.chain() {
        let s = layer.to_string();
        if !kept.iter().any(|k| k.contains(&s)) {
            kept.push(s);
        }
    }
    kept.join(": ")
}

/// A hint for a failed connect, when the error says more than it shows.
///
/// An account with `REQUIRE SSL` rejects a plaintext login as a plain 1045
/// "Access denied", which reads like a wrong password; the other cases are
/// clearer but still benefit from naming the setting to change.
pub fn connect_hint(err: &anyhow::Error, mode: SslMode) -> Option<&'static str> {
    use mysql_async::{DriverError, Error as MyErr, IoError};
    let my = err.chain().find_map(|e| e.downcast_ref::<MyErr>())?;
    match my {
        MyErr::Server(se) if se.code == 1045 && !mode.uses_tls() => Some(
            "wrong password, or the account was created with REQUIRE SSL: \
             set SSL mode to Required",
        ),
        MyErr::Server(se) if se.code == 3159 => {
            Some("the server requires TLS (require_secure_transport): set SSL mode to Required")
        }
        MyErr::Driver(DriverError::NoClientSslFlagFromServer) => {
            Some("the server does not offer TLS: set SSL mode to Disabled")
        }
        MyErr::Io(IoError::Tls(_)) if mode == SslMode::VerifyCa => Some(
            "the server certificate is not trusted: check the CA file, \
             or use SSL mode Required",
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> ConnConfig {
        serde_json::from_str(json).unwrap()
    }

    const OLD: &str =
        r#"{"name":"n","host":"h","port":1,"user":"u","database":null,"interval_ms":1000"#;

    #[test]
    fn old_profiles_keep_their_tls_behaviour() {
        let off = parse(&format!(
            r#"{OLD},"use_tls":false,"tls_skip_verify":true}}"#
        ));
        assert_eq!(off.ssl_mode, SslMode::Disabled);
        let on = parse(&format!(r#"{OLD},"use_tls":true,"tls_skip_verify":true}}"#));
        assert_eq!(on.ssl_mode, SslMode::Required);
        assert_eq!(on.max_connections, 3, "missing field takes its default");
    }

    #[test]
    fn ssl_mode_wins_over_the_legacy_flag_and_round_trips() {
        let c = parse(&format!(
            r#"{OLD},"use_tls":false,"ssl_mode":"verify_ca","ssl_ca":"C:/x/ca.pem"}}"#
        ));
        assert_eq!(c.ssl_mode, SslMode::VerifyCa);
        assert_eq!(c.ssl_ca, "C:/x/ca.pem");

        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains(r#""ssl_mode":"verify_ca""#), "{text}");
        // An older build reads only these two.
        assert!(text.contains(r#""use_tls":true"#), "{text}");
        assert!(text.contains(r#""tls_skip_verify":false"#), "{text}");
        let back: ConnConfig = serde_json::from_str(&text).unwrap();
        assert_eq!(back.ssl_mode, SslMode::VerifyCa);
    }

    #[test]
    fn an_unknown_mode_stays_encrypted() {
        let c = parse(&format!(r#"{OLD},"ssl_mode":"verify_identity"}}"#));
        assert_eq!(c.ssl_mode, SslMode::Required);
    }

    #[test]
    fn the_password_never_serializes() {
        let c = ConnConfig {
            password: "hunter2".into(),
            ..Default::default()
        };
        assert!(!serde_json::to_string(&c).unwrap().contains("hunter2"));
    }

    #[test]
    fn each_mode_maps_to_the_right_tls_options() {
        let mut c = ConnConfig::default();
        assert!(c.to_opts().ssl_opts().is_none());

        c.ssl_mode = SslMode::Required;
        let o = c.to_opts();
        let s = o.ssl_opts().unwrap();
        assert!(s.accept_invalid_certs() && s.skip_domain_validation());

        c.ssl_mode = SslMode::VerifyCa;
        let o = c.to_opts();
        let s = o.ssl_opts().unwrap();
        assert!(!s.accept_invalid_certs(), "Verify CA must check the chain");
        assert!(s.skip_domain_validation());
        assert!(s.root_certs().is_empty(), "no CA file: OS store only");

        c.ssl_ca = " C:/certs/ca.pem ".into();
        let o = c.to_opts();
        assert_eq!(o.ssl_opts().unwrap().root_certs().len(), 1);
    }

    #[test]
    fn a_missing_ca_file_is_reported_before_connecting() {
        let c = ConnConfig {
            ssl_mode: SslMode::VerifyCa,
            ssl_ca: "Z:/definitely/not/here/ca.pem".into(),
            ..Default::default()
        };
        let e = c.validate().unwrap_err().to_string();
        assert!(e.contains("CA file not found"), "{e}");

        // Not checked outside Verify CA, and an empty path means the OS store.
        let c = ConnConfig {
            ssl_mode: SslMode::Required,
            ..c
        };
        assert!(c.validate().is_ok());
    }

    fn server_err(code: u16) -> anyhow::Error {
        anyhow::Error::from(mysql_async::Error::Server(mysql_async::ServerError {
            code,
            message: "x".into(),
            state: "28000".into(),
        }))
        .context("connect")
    }

    #[test]
    fn error_text_drops_repeated_causes() {
        #[derive(Debug)]
        struct Inner;
        impl std::fmt::Display for Inner {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("root not trusted")
            }
        }
        impl std::error::Error for Inner {}

        #[derive(Debug)]
        struct Outer(Inner);
        impl std::fmt::Display for Outer {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "TLS error: `{}'", self.0)
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }

        let e = anyhow::Error::from(Outer(Inner)).context("connect");
        assert_eq!(error_text(&e), "connect: TLS error: `root not trusted'");
    }

    #[test]
    fn hints_point_at_the_ssl_mode() {
        let h = connect_hint(&server_err(1045), SslMode::Disabled).unwrap();
        assert!(h.contains("REQUIRE SSL"));
        assert!(
            connect_hint(&server_err(1045), SslMode::Required).is_none(),
            "with TLS on, 1045 really is the password"
        );
        assert!(
            connect_hint(&server_err(3159), SslMode::Disabled)
                .unwrap()
                .contains("requires TLS")
        );
        let no_tls = anyhow::Error::from(mysql_async::Error::Driver(
            mysql_async::DriverError::NoClientSslFlagFromServer,
        ));
        assert!(
            connect_hint(&no_tls, SslMode::Required)
                .unwrap()
                .contains("Disabled")
        );
        assert!(connect_hint(&anyhow::anyhow!("other"), SslMode::Disabled).is_none());
    }
}
