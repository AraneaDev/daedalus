mod compose;
mod dotenv;
mod ports;

pub(crate) use compose::find_compose_file;
#[cfg(test)]
pub use compose::run_compose_down;
pub(crate) use compose::sanitize_compose_project;
use compose::{ParsedPortEntry, parse_compose_ports, render_compose_override};
pub(crate) use compose::{
    run_compose_down_with_env, run_compose_start_with_env, run_compose_stop_with_env,
};
use daedalus_proto::WorkspaceId;
use dotenv::{EnvScanResult, rewrite_localhost_url_port, scan_env_file};
use ports::allocate_port_offset;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

pub(crate) const COMPOSE_PROJECT_NAME_ENV: &str = "COMPOSE_PROJECT_NAME";

/// Result of computing port/Compose/env isolation for a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolationPlan {
    pub slot_index: u16,
    pub port_offset: u16,
    pub compose_project_name: Option<String>,
    pub compose_override_path: Option<PathBuf>,
    pub injected_env: HashMap<String, String>,
    pub remapped_ports: HashMap<u16, u16>,
}

pub(crate) struct PreparedWorkspaceIsolation {
    pub(crate) plan: IsolationPlan,
    pub(crate) compose_override: Option<PreparedComposeOverride>,
    pub(crate) effective_host_ports: HashSet<u16>,
}

pub(crate) struct PreparedComposeOverride {
    path: PathBuf,
    yaml: String,
}

impl PreparedComposeOverride {
    pub(crate) fn install(self) -> io::Result<()> {
        crate::persistence::write_bytes_atomic(&self.path, self.yaml.as_bytes())
    }
}

pub(crate) fn workspace_compose_override_path(root_dir: &Path, id: WorkspaceId) -> PathBuf {
    root_dir
        .join(".daedalus")
        .join(format!("compose.{id}.override.yml"))
}

pub(crate) fn available_compose_project(
    preferred: String,
    id: WorkspaceId,
    reserved: &HashSet<String>,
) -> String {
    if !reserved.contains(&preferred) {
        return preferred;
    }
    let qualified = format!("{preferred}-{id}");
    if !reserved.contains(&qualified) {
        return qualified;
    }
    (2..)
        .map(|index| format!("{qualified}-{index}"))
        .find(|name| !reserved.contains(name))
        .expect("a finite set cannot reserve every project name")
}

/// Computes a conflict-free port offset, rewrites `.env` port/URL variables,
/// and generates `.daedalus/compose.override.yml` when a Compose file exists.
#[cfg(test)]
pub fn prepare_workspace_isolation(
    name: &str,
    root_dir: &Path,
    slot_index: u16,
    caller_env: &HashMap<String, String>,
) -> io::Result<IsolationPlan> {
    prepare_workspace_isolation_with_reserved(
        name,
        root_dir,
        slot_index,
        caller_env,
        &HashSet::new(),
    )
}

/// Computes a conflict-free port offset while treating `reserved_ports` as unavailable,
/// rewrites `.env` port/URL variables, and generates `.daedalus/compose.override.yml`
/// when a Compose file exists.
#[cfg(test)]
pub fn prepare_workspace_isolation_with_reserved(
    name: &str,
    root_dir: &Path,
    slot_index: u16,
    caller_env: &HashMap<String, String>,
    reserved_ports: &HashSet<u16>,
) -> io::Result<IsolationPlan> {
    prepare_workspace_isolation_with_extra_ports(
        name,
        root_dir,
        slot_index,
        caller_env,
        reserved_ports,
        &[],
    )
}

#[cfg(test)]
/// Computes a conflict-free port offset while treating `reserved_ports` as unavailable
/// and including `extra_ports` (e.g. from `.daedalus.toml` `[ports].extra`) in
/// port reservation and offset remapping.
pub fn prepare_workspace_isolation_with_extra_ports(
    name: &str,
    root_dir: &Path,
    slot_index: u16,
    caller_env: &HashMap<String, String>,
    reserved_ports: &HashSet<u16>,
    extra_ports: &[u16],
) -> io::Result<IsolationPlan> {
    let prepared = plan_workspace_isolation(
        sanitize_compose_project(name, slot_index),
        root_dir,
        slot_index,
        caller_env,
        reserved_ports,
        extra_ports,
        root_dir.join(".daedalus").join("compose.override.yml"),
    )?;
    if let Some(compose_override) = prepared.compose_override {
        compose_override.install()?;
    }
    Ok(prepared.plan)
}

/// Calculates runtime isolation and renders Compose output without writing it.
pub(crate) fn plan_workspace_isolation(
    compose_project: String,
    root_dir: &Path,
    slot_index: u16,
    caller_env: &HashMap<String, String>,
    reserved_ports: &HashSet<u16>,
    extra_ports: &[u16],
    override_path: PathBuf,
) -> io::Result<PreparedWorkspaceIsolation> {
    let scan = scan_workspace(root_dir, caller_env)?;
    plan_from_scan(
        scan,
        compose_project,
        slot_index,
        caller_env,
        reserved_ports,
        extra_ports,
        override_path,
    )
}

/// What the workspace files say about ports: the `.env` variables the caller does not
/// override, and the Compose file with its parsed port entries.
struct IsolationScan {
    env: EnvScanResult,
    compose_file: Option<PathBuf>,
    compose_services: ComposeServices,
}

type ComposeServices = BTreeMap<String, Vec<ParsedPortEntry>>;

fn scan_workspace(
    root_dir: &Path,
    caller_env: &HashMap<String, String>,
) -> io::Result<IsolationScan> {
    let mut env = scan_env_file(root_dir)?;
    env.port_vars
        .retain(|(key, _)| !caller_env.contains_key(key));
    env.url_vars
        .retain(|(key, _, _)| !caller_env.contains_key(key));
    let mut env_lookup = env.all_vars.clone();
    for (k, v) in caller_env {
        env_lookup.insert(k.clone(), v.clone());
    }

    let compose_file = find_compose_file(root_dir);
    let compose_services = match &compose_file {
        Some(path) => parse_compose_ports(path, &env_lookup)?,
        None => BTreeMap::new(),
    };
    Ok(IsolationScan {
        env,
        compose_file,
        compose_services,
    })
}

/// Allocates the port offset and assembles the plan from an already scanned workspace.
fn plan_from_scan(
    scan: IsolationScan,
    compose_project: String,
    slot_index: u16,
    caller_env: &HashMap<String, String>,
    reserved_ports: &HashSet<u16>,
    extra_ports: &[u16],
    override_path: PathBuf,
) -> io::Result<PreparedWorkspaceIsolation> {
    let base_ports = collect_base_ports(&scan.compose_services, &scan.env, extra_ports);
    let port_offset = allocate_port_offset(slot_index, &base_ports, reserved_ports)?;
    let remapped_ports = remap_ports(&base_ports, port_offset)?;
    let effective_host_ports = if port_offset == 0 {
        base_ports.into_iter().collect()
    } else {
        remapped_ports.values().copied().collect()
    };

    let mut injected_env = HashMap::new();
    let (compose_project_name, compose_override) = match scan.compose_file {
        Some(base_path) => {
            let yaml = render_compose_override(&scan.compose_services, port_offset)?;
            let project = caller_env
                .get(COMPOSE_PROJECT_NAME_ENV)
                .cloned()
                .unwrap_or(compose_project);
            injected_env.extend(compose_injection(&project, &base_path, &override_path));
            (
                Some(project).filter(|name| !name.is_empty()),
                Some(PreparedComposeOverride {
                    path: override_path,
                    yaml,
                }),
            )
        }
        None => (
            caller_env
                .get(COMPOSE_PROJECT_NAME_ENV)
                .filter(|name| !name.is_empty())
                .cloned(),
            None,
        ),
    };

    injected_env.extend(remapped_env_vars(&scan.env, port_offset));
    for (k, v) in caller_env {
        injected_env.insert(k.clone(), v.clone());
    }

    let plan = IsolationPlan {
        slot_index,
        port_offset,
        compose_project_name,
        compose_override_path: compose_override.as_ref().map(|output| output.path.clone()),
        injected_env,
        remapped_ports,
    };
    Ok(PreparedWorkspaceIsolation {
        plan,
        compose_override,
        effective_host_ports,
    })
}

/// Every host port the workspace would bind before remapping: remappable Compose
/// ports, `.env` port and localhost URL variables, and the non-zero extra ports.
fn collect_base_ports(
    compose_services: &ComposeServices,
    env: &EnvScanResult,
    extra_ports: &[u16],
) -> BTreeSet<u16> {
    let mut base_ports = BTreeSet::new();
    for entries in compose_services.values() {
        for entry in entries {
            if let ParsedPortEntry::Remappable { host_port, .. } = entry {
                base_ports.insert(*host_port);
            }
        }
    }
    for (_, port) in &env.port_vars {
        base_ports.insert(*port);
    }
    for (_, _, port) in &env.url_vars {
        base_ports.insert(*port);
    }
    for &port in extra_ports {
        if port > 0 {
            base_ports.insert(port);
        }
    }
    base_ports
}

/// Maps each base port to `base + offset`; empty when the offset is zero.
fn remap_ports(base_ports: &BTreeSet<u16>, port_offset: u16) -> io::Result<HashMap<u16, u16>> {
    let mut remapped_ports = HashMap::new();
    if port_offset > 0 {
        for &base in base_ports {
            let mapped = base.checked_add(port_offset).ok_or_else(|| {
                io::Error::new(
                    ErrorKind::InvalidInput,
                    format!("port {base} + offset {port_offset} overflows u16"),
                )
            })?;
            remapped_ports.insert(base, mapped);
        }
    }
    Ok(remapped_ports)
}

/// `COMPOSE_PROJECT_NAME` and a `COMPOSE_FILE` that layers the override over the base file.
fn compose_injection(
    project: &str,
    base_path: &Path,
    override_path: &Path,
) -> [(String, String); 2] {
    let sep = if cfg!(windows) { ";" } else { ":" };
    [
        (COMPOSE_PROJECT_NAME_ENV.to_string(), project.to_string()),
        (
            "COMPOSE_FILE".to_string(),
            format!("{}{sep}{}", base_path.display(), override_path.display()),
        ),
    ]
}

/// The `.env` port and localhost URL variables shifted by the offset; empty when it is zero.
fn remapped_env_vars(env: &EnvScanResult, port_offset: u16) -> Vec<(String, String)> {
    let mut vars = Vec::new();
    if port_offset > 0 {
        for (key, port) in &env.port_vars {
            if let Some(mapped) = port.checked_add(port_offset) {
                vars.push((key.clone(), mapped.to_string()));
            }
        }
        for (key, raw_url, _) in &env.url_vars {
            if let Some(rewritten) = rewrite_localhost_url_port(raw_url, port_offset) {
                vars.push((key.clone(), rewritten));
            }
        }
    }
    vars
}

#[cfg(test)]
mod tests {
    use super::*;
    use noyalib::compat::serde_yaml::{self, Value};
    use std::net::TcpListener;
    use tempfile::tempdir;

    #[test]
    fn parses_short_and_long_compose_ports() {
        let dir = tempdir().unwrap();
        let compose = dir.path().join("compose.yml");
        std::fs::write(
            &compose,
            r#"
services:
  web:
    image: node:20
    ports:
      - "8080:80"
      - "127.0.0.1:5432:5432"
      - "3000:3000/tcp"
      - "${WEB_PORT:-4000}:4000"
      - "9090"
  db:
    image: postgres:16
    ports:
      - target: 5432
        published: 15432
        protocol: tcp
        host_ip: 127.0.0.1
"#,
        )
        .unwrap();

        let env = HashMap::new();
        let parsed = parse_compose_ports(&compose, &env).unwrap();

        let web = parsed.get("web").unwrap();
        assert_eq!(web.len(), 5);
        assert!(matches!(
            &web[0],
            ParsedPortEntry::Remappable {
                host_ip: None,
                host_port: 8080,
                container_port,
                protocol: None,
            } if container_port == "80"
        ));
        assert!(matches!(
            &web[1],
            ParsedPortEntry::Remappable {
                host_ip: Some(ip),
                host_port: 5432,
                container_port,
                protocol: None,
            } if ip == "127.0.0.1" && container_port == "5432"
        ));
        assert!(matches!(
            &web[2],
            ParsedPortEntry::Remappable {
                host_ip: None,
                host_port: 3000,
                container_port,
                protocol: Some(proto),
            } if container_port == "3000" && proto == "tcp"
        ));
        assert!(matches!(
            &web[3],
            ParsedPortEntry::Remappable {
                host_ip: None,
                host_port: 4000,
                container_port,
                protocol: None,
            } if container_port == "4000"
        ));
        assert!(matches!(&web[4], ParsedPortEntry::Passthrough(_)));

        let db = parsed.get("db").unwrap();
        assert_eq!(db.len(), 1);
        assert!(matches!(
            &db[0],
            ParsedPortEntry::Remappable {
                host_ip: Some(ip),
                host_port: 15432,
                container_port,
                protocol: Some(proto),
            } if ip == "127.0.0.1" && container_port == "5432" && proto == "tcp"
        ));
    }

    #[test]
    fn rewrites_dotenv_ports_and_localhost_urls() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join(".env"),
            r#"
# App settings
PORT=3400
export API_PORT="8480"
DATABASE_URL=postgres://user:p@ss@localhost:5732/app?sslmode=disable
REDIS_URL='redis://127.0.0.1:6479/0'
REMOTE_URL=https://api.example.com:8443/v1
LOCAL_NO_PORT_URL=http://localhost/health
"#,
        )
        .unwrap();

        let mut caller_env = HashMap::new();
        caller_env.insert("API_PORT".to_string(), "9999".to_string());

        let plan = prepare_workspace_isolation("My App", dir.path(), 1, &caller_env).unwrap();

        assert_eq!(plan.slot_index, 1);
        assert_eq!(plan.port_offset, 100);
        assert_eq!(plan.compose_project_name, None);
        assert_eq!(plan.compose_override_path, None);

        assert_eq!(
            plan.injected_env.get("PORT").map(String::as_str),
            Some("3500")
        );
        // Caller env overrides remapped .env variable.
        assert_eq!(
            plan.injected_env.get("API_PORT").map(String::as_str),
            Some("9999")
        );
        assert_eq!(
            plan.injected_env.get("DATABASE_URL").map(String::as_str),
            Some("postgres://user:p@ss@localhost:5832/app?sslmode=disable")
        );
        assert_eq!(
            plan.injected_env.get("REDIS_URL").map(String::as_str),
            Some("redis://127.0.0.1:6579/0")
        );
        assert!(!plan.injected_env.contains_key("REMOTE_URL"));
        assert!(!plan.injected_env.contains_key("LOCAL_NO_PORT_URL"));

        assert_eq!(plan.remapped_ports.get(&3400), Some(&3500));
        assert_eq!(plan.remapped_ports.get(&5732), Some(&5832));
        assert_eq!(plan.remapped_ports.get(&6479), Some(&6579));
    }

    #[test]
    fn limits_repository_dotenv_and_compose_bytes_during_isolation_setup() {
        let padding = " ".repeat(2 * 1024 * 1024);
        for (filename, prefix) in [
            (".env", "#"),
            (".env.example", "#"),
            ("compose.yaml", "services: {}\n#"),
        ] {
            let dir = tempdir().unwrap();
            std::fs::write(dir.path().join(filename), format!("{prefix}{padding}")).unwrap();
            let error =
                prepare_workspace_isolation("fixture", dir.path(), 0, &HashMap::new()).unwrap_err();
            assert!(error.to_string().contains("2 MiB"), "{filename}: {error}");
        }
    }

    #[test]
    fn caller_environment_excludes_shadowed_dotenv_ports_from_offset_selection() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join(".env"),
            "PORT=65535\nCACHE_URL=http://localhost:65535/cache\n",
        )
        .unwrap();
        let caller_env = HashMap::from([
            ("PORT".into(), "3000".into()),
            ("CACHE_URL".into(), "https://example.com/cache".into()),
        ]);

        let plan = prepare_workspace_isolation("override", dir.path(), 1, &caller_env).unwrap();

        assert_eq!(plan.port_offset, 100);
        assert!(plan.remapped_ports.is_empty());
        assert_eq!(plan.injected_env, caller_env);
    }

    #[test]
    fn falls_back_to_env_example_and_skips_remap_for_slot_zero() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join(".env.example"),
            "PORT=4500\nDATABASE_URL=postgres://localhost:5432/db\n",
        )
        .unwrap();

        let plan = prepare_workspace_isolation("primary", dir.path(), 0, &HashMap::new()).unwrap();

        assert_eq!(plan.port_offset, 0);
        assert!(plan.remapped_ports.is_empty());
        assert!(!plan.injected_env.contains_key("PORT"));
        assert!(!plan.injected_env.contains_key("DATABASE_URL"));
    }

    #[test]
    fn bumps_port_block_on_real_tcp_conflict() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "PORT=3000\n").unwrap();

        let blocker = TcpListener::bind(("127.0.0.1", 3100))
            .expect("port 3100 must be free before blocking it for conflict test");

        let plan =
            prepare_workspace_isolation("wt-conflict", dir.path(), 1, &HashMap::new()).unwrap();

        drop(blocker);

        assert_eq!(plan.slot_index, 1);
        assert_eq!(plan.port_offset, 200);
        assert_eq!(plan.remapped_ports.get(&3000), Some(&3200));
        assert_eq!(
            plan.injected_env.get("PORT").map(String::as_str),
            Some("3200")
        );
    }

    #[test]
    fn skips_reserved_ports_from_other_workspaces() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "PORT=3000\n").unwrap();

        let reserved = HashSet::from([3200]);
        let plan = prepare_workspace_isolation_with_reserved(
            "wt-reserved",
            dir.path(),
            2,
            &HashMap::new(),
            &reserved,
        )
        .unwrap();

        assert_eq!(plan.slot_index, 2);
        assert_eq!(plan.port_offset, 300);
        assert_eq!(plan.remapped_ports.get(&3000), Some(&3300));
        assert_eq!(
            plan.injected_env.get("PORT").map(String::as_str),
            Some("3300")
        );
    }

    #[test]
    fn generates_compose_override_with_override_tag_and_env() {
        let dir = tempdir().unwrap();
        let compose_path = dir.path().join("docker-compose.yaml");
        std::fs::write(
            &compose_path,
            r#"
services:
  web:
    ports:
      - "${WEB_PORT:-4200}:3000/tcp"
      - "127.0.0.1:8280:80"
      - "9090"
  db:
    ports:
      - target: 5432
        published: 5632
        host_ip: 127.0.0.1
        protocol: tcp
"#,
        )
        .unwrap();

        let plan = prepare_workspace_isolation("My Repo!", dir.path(), 1, &HashMap::new()).unwrap();

        let override_path = plan
            .compose_override_path
            .as_ref()
            .expect("override path must be set");
        assert!(override_path.is_file());
        assert_eq!(
            override_path,
            &dir.path().join(".daedalus").join("compose.override.yml")
        );
        assert_eq!(plan.compose_project_name.as_deref(), Some("my-repo-wt1"));
        assert_eq!(
            plan.injected_env
                .get("COMPOSE_PROJECT_NAME")
                .map(String::as_str),
            Some("my-repo-wt1")
        );
        let sep = if cfg!(windows) { ";" } else { ":" };
        assert_eq!(
            plan.injected_env.get("COMPOSE_FILE").map(String::as_str),
            Some(format!("{}{sep}{}", compose_path.display(), override_path.display()).as_str())
        );

        let yaml_text = std::fs::read_to_string(override_path).unwrap();
        assert!(yaml_text.contains("!override"), "yaml was:\n{yaml_text}");
        assert!(
            yaml_text.contains("4300:3000/tcp"),
            "yaml was:\n{yaml_text}"
        );
        assert!(
            yaml_text.contains("127.0.0.1:8380:80"),
            "yaml was:\n{yaml_text}"
        );
        assert!(yaml_text.contains("9090"), "yaml was:\n{yaml_text}");
        assert!(
            yaml_text.contains("127.0.0.1:5732:5432/tcp"),
            "yaml was:\n{yaml_text}"
        );

        // Verify the YAML parses back with `!override` tags intact.
        let parsed: Value = serde_yaml::from_str(&yaml_text).unwrap();
        let web_ports = &parsed["services"]["web"]["ports"];
        assert!(matches!(
            web_ports,
            Value::Tagged(tagged) if tagged.tag().nobang() == "override"
        ));
    }

    #[test]
    fn resolves_bare_env_var_in_compose_and_handles_ipv6_short_syntax() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "APP_PORT=4600\n").unwrap();
        std::fs::write(
            dir.path().join("compose.yml"),
            r#"
services:
  app:
    ports:
      - "${APP_PORT}:8080"
      - "[::1]:5932:5432"
"#,
        )
        .unwrap();

        let plan = prepare_workspace_isolation("app", dir.path(), 1, &HashMap::new()).unwrap();
        assert_eq!(plan.remapped_ports.get(&4600), Some(&4700));
        assert_eq!(plan.remapped_ports.get(&5932), Some(&6032));

        let yaml_text =
            std::fs::read_to_string(plan.compose_override_path.as_ref().unwrap()).unwrap();
        assert!(yaml_text.contains("4700:8080"), "yaml was:\n{yaml_text}");
        assert!(
            yaml_text.contains("[::1]:6032:5432"),
            "yaml was:\n{yaml_text}"
        );
    }

    #[test]
    fn errors_when_port_offset_overflows_u16() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "PORT=65500\n").unwrap();

        let err = prepare_workspace_isolation("overflow", dir.path(), 1, &HashMap::new())
            .expect_err("65500 + 100 should overflow u16 across all probe blocks");
        assert_eq!(err.kind(), ErrorKind::AddrInUse);
    }

    #[test]
    fn sanitize_compose_project_matches_spec_examples() {
        assert_eq!(sanitize_compose_project("myrepo", 0), "myrepo");
        assert_eq!(sanitize_compose_project("myrepo", 1), "myrepo-wt1");
        assert_eq!(sanitize_compose_project("---", 0), "daedalus");
        assert_eq!(
            sanitize_compose_project("Feat/Auth_V2", 3),
            "feat-auth_v2-wt3"
        );
    }

    #[test]
    fn extra_ports_are_remapped_and_avoid_reserved_and_bound_conflicts() {
        let dir = tempdir().unwrap();
        let blocker = TcpListener::bind(("127.0.0.1", 19100))
            .expect("port 19100 must be free before blocking");
        let reserved = HashSet::from([19280]);

        let plan = prepare_workspace_isolation_with_extra_ports(
            "extra",
            dir.path(),
            1,
            &HashMap::new(),
            &reserved,
            &[0, 19000, 19080],
        )
        .unwrap();
        drop(blocker);

        // Slot 1 starts at offset 100 (19100 blocked by TCP listener),
        // bumps to offset 200 (19280 blocked by reserved_ports),
        // and lands on offset 300.
        assert_eq!(plan.port_offset, 300);
        assert_eq!(plan.remapped_ports.get(&19000), Some(&19300));
        assert_eq!(plan.remapped_ports.get(&19080), Some(&19380));
        assert!(!plan.remapped_ports.contains_key(&0));
    }

    #[test]
    fn collect_base_ports_merges_compose_env_and_nonzero_extra_ports() {
        let compose = BTreeMap::from([(
            "web".to_string(),
            vec![ParsedPortEntry::Remappable {
                host_ip: None,
                host_port: 8080,
                container_port: "80".to_string(),
                protocol: None,
            }],
        )]);
        let env = EnvScanResult {
            all_vars: HashMap::new(),
            port_vars: vec![("DB_PORT".to_string(), 5432)],
            url_vars: vec![(
                "API_URL".to_string(),
                "http://localhost:3000".to_string(),
                3000,
            )],
        };

        let ports = collect_base_ports(&compose, &env, &[0, 9000, 8080]);

        assert_eq!(ports, BTreeSet::from([3000, 5432, 8080, 9000]));
    }

    #[test]
    fn remap_ports_reports_overflow_and_skips_zero_offset() {
        let base = BTreeSet::from([3000, 65_500]);

        assert!(remap_ports(&base, 0).unwrap().is_empty());
        assert_eq!(
            remap_ports(&BTreeSet::from([3000]), 100).unwrap(),
            HashMap::from([(3000, 3100)])
        );
        let err = remap_ports(&base, 100).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
        assert_eq!(err.to_string(), "port 65500 + offset 100 overflows u16");
    }
}
