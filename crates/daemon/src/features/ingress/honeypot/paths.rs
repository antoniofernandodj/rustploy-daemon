//! Quais endereços são isca, e com que prêmio.
//!
//! Dois tipos, porque o risco de atrapalhar um site de verdade é diferente:
//! - [`Bait::Never`]: nenhum site serve isto de propósito (`/.env`, `/.git/config`). A armadilha responde
//!   **antes** do site, o que também esconde um arquivo desses publicado por engano.
//! - [`Bait::IfMissing`]: pode ser do site (`/login`, `/admin`). O site responde primeiro, e a armadilha só
//!   entra se ele disser 404.

use super::game::Prize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bait {
    Never(Prize),
    IfMissing(Prize),
}

/// Só a raiz do site: `/usuario/repo/src/.env.example` num Gitea é uma página legítima.
const NEVER_FOLDERS: [(&str, Prize); 5] = [
    (".git", Prize::ApiKey),
    (".svn", Prize::ApiKey),
    (".aws", Prize::CloudKeys),
    (".ssh", Prize::AdminPassword),
    (".docker", Prize::CloudKeys),
];

const NEVER_FILES: [(&str, Prize); 5] = [
    ("/.npmrc", Prize::ApiKey),
    ("/.htpasswd", Prize::AdminPassword),
    ("/.git-credentials", Prize::ApiKey),
    ("/.vscode/sftp.json", Prize::AdminPassword),
    ("/wp-config.php.bak", Prize::Database),
];

/// Casa o endereço exato e tudo abaixo dele.
const IF_MISSING: [(&str, Prize); 38] = [
    ("/login", Prize::AdminPassword),
    ("/signin", Prize::AdminPassword),
    ("/auth", Prize::ApiKey),
    ("/oauth/token", Prize::ApiKey),
    ("/token", Prize::ApiKey),
    ("/api/auth", Prize::ApiKey),
    ("/api/login", Prize::AdminPassword),
    ("/api/signin", Prize::AdminPassword),
    ("/api/token", Prize::ApiKey),
    ("/api/tokens", Prize::ApiKey),
    ("/api/keys", Prize::ApiKey),
    ("/api/secrets", Prize::ApiKey),
    ("/api/admin", Prize::AdminPassword),
    ("/api/users", Prize::AdminPassword),
    ("/api/config", Prize::ApiKey),
    ("/api/.env", Prize::Database),
    ("/api/v1/auth", Prize::ApiKey),
    ("/api/v1/login", Prize::AdminPassword),
    ("/api/v1/users", Prize::AdminPassword),
    ("/api/v1/secrets", Prize::ApiKey),
    ("/admin", Prize::AdminPassword),
    ("/administrator", Prize::AdminPassword),
    ("/wp-login.php", Prize::AdminPassword),
    ("/wp-admin", Prize::AdminPassword),
    ("/wp-json/wp/v2/users", Prize::AdminPassword),
    ("/xmlrpc.php", Prize::AdminPassword),
    ("/phpmyadmin", Prize::Database),
    ("/pma", Prize::Database),
    ("/adminer.php", Prize::Database),
    ("/phpinfo.php", Prize::Database),
    ("/actuator", Prize::Database),
    ("/backup.sql", Prize::Database),
    ("/dump.sql", Prize::Database),
    ("/db.sql", Prize::Database),
    ("/credentials.json", Prize::CloudKeys),
    ("/secrets.json", Prize::CloudKeys),
    ("/server-status", Prize::ApiKey),
    ("/debug", Prize::ApiKey),
];

fn is_at_or_below(path: &str, base: &str) -> bool {
    path.strip_prefix(base)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// `/.env`, `/.env.production`…
pub fn is_env_file(path: &str) -> bool {
    let first = path.trim_start_matches('/').split('/').next();
    first.is_some_and(|name| name == ".env" || name.starts_with(".env."))
}

pub fn classify(path: &str) -> Option<Bait> {
    let path = path.to_ascii_lowercase();
    if is_env_file(&path) {
        return Some(Bait::Never(Prize::Database));
    }
    if let Some((_, prize)) = NEVER_FILES.iter().find(|(file, _)| *file == path) {
        return Some(Bait::Never(*prize));
    }
    let first = path.trim_start_matches('/').split('/').next();
    if let Some((_, prize)) = NEVER_FOLDERS.iter().find(|(name, _)| first == Some(name)) {
        return Some(Bait::Never(*prize));
    }
    IF_MISSING
        .iter()
        .find(|(base, _)| is_at_or_below(&path, base))
        .map(|(_, prize)| Bait::IfMissing(*prize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separa_o_que_nunca_e_do_site_do_que_pode_ser() {
        for path in [
            "/.env",
            "/.ENV.production",
            "/.git/config",
            "/.aws/credentials",
        ] {
            assert!(matches!(classify(path), Some(Bait::Never(_))), "{path}");
        }
        for path in ["/login", "/login/", "/api/auth/session", "/wp-admin/x.php"] {
            assert!(matches!(classify(path), Some(Bait::IfMissing(_))), "{path}");
        }
    }

    #[test]
    fn enderecos_comuns_de_um_site_ficam_de_fora() {
        for path in [
            "/",
            "/index.html",
            "/loginho",
            "/authors",
            "/ana/repo/src/branch/main/.env.example",
            "/ana/repo.git/info/refs",
            "/.well-known/oauth-protected-resource",
            "/.well-known/security.txt",
            "/mcp",
            "/api/produtos",
        ] {
            assert_eq!(classify(path), None, "{path}");
        }
    }
}
