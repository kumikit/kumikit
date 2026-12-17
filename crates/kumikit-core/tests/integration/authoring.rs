//! The plugin authoring commands (ADR 0049; `docs/spec/10-distribution.md#authoring`):
//! `kumikit plugin init` for every template, then `check`; `docs`, `skill`, and
//! `registry-entry`. Building the generated projects for real is
//! `scripts/check-templates.sh`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use kumikit_package::SigningKey;

struct Run {
    ok: bool,
    out: String,
}

fn kumikit(cwd: &Path, args: &[&str]) -> Run {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_kumikit"))
        .arg("plugin")
        .args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    Run {
        ok: out.status.success(),
        out: format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

/// Stands in for the build: `check` needs the component file to exist.
fn fake_build(project: &Path) {
    for pkg in ["package", "core/package"] {
        let m = project.join(pkg).join("plugin.toml");
        if m.exists()
            && std::fs::read_to_string(&m)
                .unwrap()
                .contains("wasm = \"plugin.wasm\"")
        {
            std::fs::write(project.join(pkg).join("plugin.wasm"), b"\0asm").unwrap();
        }
    }
}

#[test]
fn init_makes_a_project_that_checks_for_every_kind() {
    let tmp = tempfile::tempdir().unwrap();
    for t in kumikit_authoring::templates() {
        let name = format!("my-{}", t.kind);
        let r = kumikit(tmp.path(), &["init", t.kind, &name]);
        assert!(r.ok, "{}: {}", t.kind, r.out);
        assert!(
            r.out.contains(&format!("plugin id local.{name}")),
            "{}",
            r.out
        );
        let project = tmp.path().join(&name);
        assert!(project.join("AGENTS.md").is_file());
        assert!(!project.join(kumikit_authoring::TEMPLATE_FILE).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(project.join("build.sh"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111, "build.sh is executable");
        }
        fake_build(&project);
        for p in t.packages {
            let r = kumikit(&project, &["check", p.dir]);
            assert!(r.ok, "{} {}: {}", t.kind, p.dir, r.out);
            assert!(r.out.contains("no problems found"), "{}", r.out);
            assert!(r.out.contains(&format!("local.{name}")), "{}", r.out);
        }
    }
    // Not into a folder with files in it.
    let r = kumikit(
        tmp.path(),
        &["init", "core-rust", "x", "--dir", "my-core-rust"],
    );
    assert!(!r.ok);
    assert!(r.out.contains("is not empty"), "{}", r.out);
    let r = kumikit(tmp.path(), &["init", "core-rust", "x", "--id", "Acme.x"]);
    assert!(!r.ok);
    assert!(r.out.contains("is not a plugin id"), "{}", r.out);
    let r = kumikit(tmp.path(), &["init", "nope", "x"]);
    assert!(!r.ok);
    assert!(
        r.out
            .contains("provider-acp, core-rust, ui-panel, core-and-ui"),
        "{}",
        r.out
    );
}

#[test]
fn the_embedded_plugin_api_is_this_cores() {
    assert_eq!(
        kumikit_authoring::version("plugin_api"),
        Some(
            kumikit_plugin_host::manifest::PLUGIN_API
                .to_string()
                .as_str()
        )
    );
}

#[test]
fn docs_prints_every_topic_and_refuses_unknown_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let r = kumikit(tmp.path(), &["docs"]);
    assert!(r.ok);
    for t in kumikit_authoring::TOPICS {
        assert!(r.out.contains(&format!("`{}`", t.name)), "{}", t.name);
        let r = kumikit(tmp.path(), &["docs", t.name]);
        assert!(r.ok, "{}: {}", t.name, r.out);
        assert!(r.out.starts_with("# "), "{}", t.name);
    }
    let r = kumikit(tmp.path(), &["docs", "wit/kumikit-plugin"]);
    assert!(
        r.ok && r.out.contains("package kumikit:plugin@"),
        "{}",
        r.out
    );
    let r = kumikit(tmp.path(), &["docs", "nope"]);
    assert!(!r.ok);
    assert!(r.out.contains("no topic `nope`"), "{}", r.out);
}

#[test]
fn skill_prints_or_writes_only_when_asked() {
    let tmp = tempfile::tempdir().unwrap();
    let r = kumikit(tmp.path(), &["skill"]);
    assert!(r.ok);
    assert!(
        r.out.starts_with("---\nname: kumikit-plugins\n"),
        "{}",
        r.out
    );
    assert_eq!(
        std::fs::read_dir(tmp.path()).unwrap().count(),
        0,
        "printing writes nothing"
    );
    let r = kumikit(tmp.path(), &["skill", "--out", "skills"]);
    assert!(r.ok, "{}", r.out);
    let file = tmp.path().join("skills/kumikit-plugins/SKILL.md");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        kumikit_authoring::skill_md()
    );
    let r = kumikit(tmp.path(), &["skill", "--out", "skills"]);
    assert!(!r.ok);
    assert!(r.out.contains("--force"), "{}", r.out);
    assert!(kumikit(tmp.path(), &["skill", "--out", "skills", "--force"]).ok);
}

/// A signed `<id>-<version>.kkp` of the provider-acp template in `dir`.
fn signed_package(
    dir: &Path,
    id: &str,
    version: &str,
    key: Option<&SigningKey>,
) -> std::path::PathBuf {
    let project = dir.join(format!("{id}-{version}"));
    for f in kumikit_authoring::generate("provider-acp", "agent", Some(id)).unwrap() {
        let path = project.join(&f.path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, f.contents).unwrap();
    }
    let manifest = project.join("package/plugin.toml");
    let text = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("version = \"0.1.0\"", &format!("version = \"{version}\""));
    std::fs::write(&manifest, text).unwrap();
    let file = dir.join(format!("{id}-{version}.kkp"));
    kumikit_package::pack_signed(&project.join("package"), &file, key).unwrap();
    file
}

#[test]
fn registry_entry_writes_files_the_registry_accepts() {
    let tmp = tempfile::tempdir().unwrap();
    let (key, _) = SigningKey::generate().unwrap();
    let url = "https://example.com/acme.agent-0.1.0.kkp";
    let v1 = signed_package(tmp.path(), "acme.agent", "0.1.0", Some(&key));
    let reg = tmp.path().join("registry");
    let file = v1.to_str().unwrap();
    let r = kumikit(
        tmp.path(),
        &[
            "registry-entry",
            file,
            "--url",
            url,
            "--out",
            "registry",
            "--github",
            "jane",
            "--early",
        ],
    );
    assert!(r.ok, "{}", r.out);
    assert!(
        r.out.contains(&format!("signed by {}", key.public())),
        "{}",
        r.out
    );
    let publisher = std::fs::read_to_string(reg.join("publishers/acme.toml")).unwrap();
    assert!(publisher.contains(&key.public().to_string()), "{publisher}");
    assert!(
        publisher.contains("jane") && publisher.contains("early = true"),
        "{publisher}"
    );
    let plugin = std::fs::read_to_string(reg.join("plugins/acme/agent.toml")).unwrap();
    let sha = kumikit_package::sha256_file(&v1).unwrap();
    assert!(plugin.contains(&sha) && plugin.contains(url), "{plugin}");
    assert!(
        plugin.contains("my-agent-acp"),
        "the permissions are copied: {plugin}"
    );
    let mut errors = Vec::new();
    let loaded = kumikit_registry_tool::load(&reg, &mut errors);
    assert_eq!(errors, Vec::<String>::new());
    assert_eq!(loaded.plugins["acme.agent"].versions.len(), 1);

    // The same version again is refused; a new one is added.
    let r = kumikit(
        tmp.path(),
        &["registry-entry", file, "--url", url, "--out", "registry"],
    );
    assert!(!r.ok);
    assert!(r.out.contains("already has version 0.1.0"), "{}", r.out);
    let v2 = signed_package(tmp.path(), "acme.agent", "0.2.0", Some(&key));
    let r = kumikit(
        tmp.path(),
        &[
            "registry-entry",
            v2.to_str().unwrap(),
            "--url",
            "https://example.com/2.kkp",
            "--out",
            "registry",
        ],
    );
    assert!(r.ok, "{}", r.out);
    let loaded = kumikit_registry_tool::load(&reg, &mut errors);
    assert_eq!(errors, Vec::<String>::new());
    let versions: Vec<&str> = loaded.plugins["acme.agent"]
        .versions
        .iter()
        .map(|v| v.version.as_str())
        .collect();
    assert_eq!(versions, ["0.1.0", "0.2.0"]);

    // Another key for the same publisher is refused, and nothing changes.
    let (other, _) = SigningKey::generate().unwrap();
    let v3 = signed_package(tmp.path(), "acme.other", "0.1.0", Some(&other));
    let before = std::fs::read_to_string(reg.join("publishers/acme.toml")).unwrap();
    let r = kumikit(
        tmp.path(),
        &[
            "registry-entry",
            v3.to_str().unwrap(),
            "--url",
            url,
            "--out",
            "registry",
        ],
    );
    assert!(!r.ok);
    assert!(r.out.contains("refuses a changed key"), "{}", r.out);
    assert!(!reg.join("plugins/acme/other.toml").exists());
    assert_eq!(
        std::fs::read_to_string(reg.join("publishers/acme.toml")).unwrap(),
        before
    );
}

#[test]
fn registry_entry_refuses_what_no_registry_accepts() {
    let tmp = tempfile::tempdir().unwrap();
    let (key, _) = SigningKey::generate().unwrap();
    let url = "https://example.com/p.kkp";
    let unsigned = signed_package(tmp.path(), "acme.agent", "0.1.0", None);
    let r = kumikit(
        tmp.path(),
        &["registry-entry", unsigned.to_str().unwrap(), "--url", url],
    );
    assert!(!r.ok);
    assert!(r.out.contains("is not signed"), "{}", r.out);
    let local = signed_package(tmp.path(), "local.agent", "0.1.0", Some(&key));
    let r = kumikit(
        tmp.path(),
        &["registry-entry", local.to_str().unwrap(), "--url", url],
    );
    assert!(!r.ok);
    assert!(r.out.contains("cannot be published"), "{}", r.out);
    let signed = signed_package(tmp.path(), "acme.signed", "0.1.0", Some(&key));
    for bad in [
        "http://example.com/p.kkp",
        "file:///tmp/p.kkp",
        "example.com/p.kkp",
    ] {
        let r = kumikit(
            tmp.path(),
            &["registry-entry", signed.to_str().unwrap(), "--url", bad],
        );
        assert!(!r.ok, "{bad}");
        assert!(r.out.contains("must be an https URL"), "{}", r.out);
    }
    assert!(
        !tmp.path().join("publishers").exists(),
        "nothing was written"
    );
    assert!(!tmp.path().join("plugins").exists());
}
