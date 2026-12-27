// Embeds the logo, Buddy's name and buddy.manifest (Per-Monitor-V2 DPI
// awareness, asInvoker) into the programs. `buddy` checks at startup that the
// manifest took effect and refuses to run otherwise.
mod resource;

fn main() {
    println!("cargo:rerun-if-changed=resource.rs");
    resource::embed("Buddy");
}
