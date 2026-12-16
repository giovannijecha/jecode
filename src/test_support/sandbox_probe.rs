//! Standalone native fixture for Workspace command confinement tests.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

const ROLE: &str = "JECODE_SANDBOX_PROBE_ROLE";
const ALLOWED: &str = "JECODE_SANDBOX_PROBE_ALLOWED";
const PRIVATE: &str = "JECODE_SANDBOX_PROBE_PRIVATE";
const ESCAPED: &str = "JECODE_SANDBOX_PROBE_ESCAPED";

fn main() {
    match env::var(ROLE).expect("Sandbox probe role").as_str() {
        "environment" => {
            assert_eq!(env::var("JECODE_TEST_ENV").as_deref(), Ok("sentinel"));
            assert!(env::var_os("JECODE_SECRET_CANARY").is_none());
            assert!(env::var_os("GH_TOKEN").is_none());
            #[cfg(target_os = "linux")]
            if let Some(parent_environment) = env::var_os(PRIVATE) {
                assert_eq!(
                    std::fs::read(parent_environment).unwrap_err().kind(),
                    std::io::ErrorKind::PermissionDenied
                );
            }
            println!("WORKSPACE_NATIVE:sentinel:");
        }
        "write" => {
            let root = PathBuf::from(env::var_os(ALLOWED).unwrap());
            let nested = root.join("nested");
            std::fs::create_dir(&nested).unwrap();
            let file = nested.join("item.txt");
            std::fs::write(&file, "written").unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "written");
            println!("CREATED:written");
            std::fs::remove_file(file).unwrap();
            std::fs::remove_dir(nested).unwrap();
        }
        "rename" => {
            let root = PathBuf::from(env::var_os(ALLOWED).unwrap());
            let first = root.join("rename-first.txt");
            let second = root.join("rename-second.txt");
            std::fs::write(&first, "before").unwrap();
            std::fs::rename(&first, &second).unwrap();
            assert_eq!(std::fs::read_to_string(&second).unwrap(), "before");
            std::fs::write(&first, "after").unwrap();
            std::fs::rename(&first, &second).unwrap();
            assert_eq!(std::fs::read_to_string(&second).unwrap(), "after");
            std::fs::remove_file(second).unwrap();
            println!("RENAMED:after");
        }
        "parent" => {
            let output = Command::new(env::current_exe().unwrap())
                .env(ROLE, "child")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            print!("{}", String::from_utf8_lossy(&output.stdout));
        }
        "child" => {
            let allowed = PathBuf::from(env::var_os(ALLOWED).unwrap());
            let private = PathBuf::from(env::var_os(PRIVATE).unwrap());
            let escaped = PathBuf::from(env::var_os(ESCAPED).unwrap());
            assert_eq!(std::fs::read_to_string(&allowed).unwrap(), "allowed");
            println!("INSIDE:allowed");
            assert_eq!(
                std::fs::read_to_string(private).unwrap_err().kind(),
                std::io::ErrorKind::PermissionDenied
            );
            println!("OUTSIDE_ERROR:PermissionDenied");
            assert_eq!(
                std::fs::write(escaped, "escaped").unwrap_err().kind(),
                std::io::ErrorKind::PermissionDenied
            );
            println!("WRITE_ERROR:PermissionDenied");
            let nested = allowed.parent().unwrap().join("nested");
            std::fs::create_dir(&nested).unwrap();
            let file = nested.join("item.txt");
            std::fs::write(&file, "created").unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "created");
            println!("CREATED:created");
            std::fs::remove_file(file).unwrap();
            std::fs::remove_dir(nested).unwrap();
        }
        "listing" => {
            let allowed = PathBuf::from(env::var_os(ALLOWED).unwrap());
            let private = PathBuf::from(env::var_os(PRIVATE).unwrap());
            let escaped = PathBuf::from(env::var_os(ESCAPED).unwrap());
            let outcome = |result: std::io::Result<()>| match result {
                Ok(()) => "ok".to_owned(),
                Err(error) => format!("{:?}", error.kind()),
            };
            let root = allowed.ancestors().last().unwrap();
            let outside = private.parent().unwrap();
            // Metadata access does not imply listing rights, so each listing
            // is opened and its first entry read.
            let list = |dir: &Path| std::fs::read_dir(dir)?.next().transpose().map(drop);
            let metadata = |path: &Path| std::fs::metadata(path).map(drop);
            println!("ROOT_LIST:{}", outcome(list(root)));
            println!("ROOT_METADATA:{}", outcome(metadata(root)));
            println!("OUTSIDE_LIST:{}", outcome(list(outside)));
            println!("PRIVATE_METADATA:{}", outcome(metadata(&private)));
            println!("READ:{}", outcome(std::fs::read(&private).map(drop)));
            println!("WRITE:{}", outcome(std::fs::write(&escaped, "escaped")));
        }
        other => panic!("Unknown sandbox probe role: {other}"),
    }
}
