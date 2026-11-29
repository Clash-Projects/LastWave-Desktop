use std::env;
use std::fs;
use std::path::Path;

const MASK: [u8; 8] = [0x5A, 0x3F, 0x7E, 0x1B, 0x92, 0x4C, 0xA1, 0x6D];

fn read_env_file_secret(path: &Path) -> String {
    let Ok(text) = fs::read_to_string(path) else {
        return String::new();
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("ADDON_CLIENT_SECRET=") {
            let mut val = rest.trim();
            if val.len() >= 2
                && ((val.starts_with('"') && val.ends_with('"'))
                    || (val.starts_with('\'') && val.ends_with('\'')))
            {
                val = &val[1..val.len() - 1];
            }
            return val.trim().to_string();
        }
    }
    String::new()
}

fn main() {
    println!("cargo:rerun-if-env-changed=ADDON_CLIENT_SECRET");

    let env_path = Path::new("../../.env");
    if env_path.exists() {
        println!("cargo:rerun-if-changed=../../.env");
    }

    let secret = env::var("ADDON_CLIENT_SECRET")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| read_env_file_secret(env_path));

    let obfuscated: Vec<String> = secret
        .as_bytes()
        .iter()
        .enumerate()
        .map(|(i, b)| (b ^ MASK[i % MASK.len()]).to_string())
        .collect();

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR not set");
    let dest = Path::new(&out_dir).join("addon_secret.rs");
    let code = format!(
        "const ADDON_CLIENT_SECRET_BYTES: &[u8] = &[{}];\n",
        obfuscated.join(", ")
    );
    fs::write(dest, code).expect("failed to write addon_secret.rs");
}
