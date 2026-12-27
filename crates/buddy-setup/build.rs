// Puts Buddy's programs into the setup program. BUDDY_PROGRAMS names the
// folder they were built in (package.ps1 sets it); without it, the setup is
// built empty and says so when started.
#[path = "../buddy-app/resource.rs"]
mod resource;

fn main() {
    println!("cargo:rerun-if-changed=../buddy-app/resource.rs");
    println!("cargo:rerun-if-env-changed=BUDDY_PROGRAMS");
    resource::embed("Buddy Setup");
    let mut code = String::from("pub const PROGRAMS: &[(&str, &[u8])] = &[");
    if let Ok(dir) = std::env::var("BUDDY_PROGRAMS") {
        for name in ["buddy.exe", "buddyw.exe"] {
            let file = std::path::Path::new(&dir).join(name);
            assert!(file.exists(), "{} is missing", file.display());
            println!("cargo:rerun-if-changed={}", file.display());
            code += &format!(
                "({name:?}, include_bytes!({:?})),",
                file.display().to_string()
            );
        }
    }
    code += "];";
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("programs.rs");
    std::fs::write(out, code).expect("writing programs.rs");
}
