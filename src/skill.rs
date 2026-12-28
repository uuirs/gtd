use std::{env, fs, path::PathBuf};

const FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../skills/gtd/SKILL.md")),
    (
        "agents/openai.yaml",
        include_str!("../skills/gtd/agents/openai.yaml"),
    ),
];

pub fn install(args: &[String], json: bool) -> Result<(), String> {
    let force = match args {
        [name] if name == "codex" => false,
        [name, flag] if name == "codex" && flag == "--force" => true,
        _ => return Err("usage: gtd install-skill codex [--force]".into()),
    };
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("absolute user home required")?;
    let dir = home.join(".agents/skills/gtd");
    let mut pending = Vec::new();
    for &(name, body) in FILES {
        let path = dir.join(name);
        match fs::read(&path) {
            Ok(bytes) if bytes == body.as_bytes() => continue,
            Ok(_) if !force => {
                return Err(format!(
                    "existing {name} differs; review before using --force"
                ))
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => pending.push((path, body)),
        }
    }
    for (path, body) in &pending {
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        let mut file = fs::File::create_new(&tmp).map_err(|e| e.to_string())?;
        use std::io::Write;
        let result = file.write_all(body.as_bytes()).and_then(|_| {
            drop(file);
            if force {
                fs::rename(&tmp, path)
            } else {
                fs::hard_link(&tmp, path)
            }
        });
        let _ = fs::remove_file(&tmp);
        result.map_err(|e| e.to_string())?;
    }
    let status = if pending.is_empty() {
        "unchanged"
    } else {
        "installed"
    };
    if json {
        println!(r#"{{"skill":"gtd","target":"codex","status":"{status}"}}"#);
    } else {
        println!("Codex skill $gtd {status} in ~/.agents/skills/gtd");
    }
    Ok(())
}
