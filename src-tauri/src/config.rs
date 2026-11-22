// 本地密钥读取：环境变量优先，其次查找工作目录与可执行文件祖先目录下的 .env.local

use std::env;
use std::fs;
use std::path::PathBuf;

pub fn secret(name: &str) -> Option<String> {
    if let Ok(value) = env::var(name) {
        let value = value.trim().to_string();
        if !value.is_empty() {
            return Some(value);
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        candidates.push(cwd.clone());
        candidates.push(cwd.join(".."));
    }
    if let Ok(exe) = env::current_exe() {
        let mut dir = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..6 {
            if let Some(current) = dir {
                candidates.push(current.clone());
                dir = current.parent().map(|p| p.to_path_buf());
            }
        }
    }

    for dir in candidates {
        let file = dir.join(".env.local");
        if let Ok(text) = fs::read_to_string(&file) {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') || !line.contains('=') {
                    continue;
                }
                let (key, value) = line.split_once('=').unwrap();
                if key.trim() == name {
                    let value = value
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'')
                        .to_string();
                    if !value.is_empty() {
                        return Some(value);
                    }
                }
            }
        }
    }

    None
}
