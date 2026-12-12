use jackdaw_project_build::{
    linkage,
    plan::{self, SdkManifest},
    sdk_paths::SdkPaths,
    shim, shim_spec_for_project,
};
use std::{fs, path::Path};
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let op = &args[1];
    let sdkroot = Path::new(&args[2]);
    let root = Path::new(&args[3]);
    let sdk = SdkPaths::for_installed_root(sdkroot);
    let svh = linkage::sdk_svh(&sdk.dylib, sdk.toolchain.as_deref()).unwrap();
    let manifest = SdkManifest::load(&sdk.manifest).unwrap();
    if op == "gen" {
        let mut table = String::from(
            "[package]\nname='jackdaw_shim'\nversion='0.0.0'\nedition='2024'\npublish=false\n[workspace]\n[dependencies]\nbevy={git='https://github.com/bevyengine/bevy',branch='main',default-features=false}\n",
        );
        let mut examples = String::new();
        let mut receipt = vec![];
        for project in &args[4..] {
            let path = Path::new(project);
            let spec = shim_spec_for_project(path).unwrap();
            let doc: toml::Table =
                toml::from_str(&fs::read_to_string(path.join("Cargo.toml")).unwrap()).unwrap();
            let meta = &doc["package"]["metadata"]["jackdaw"];
            let id = meta["id"].as_str().unwrap();
            assert!(id.split('.').all(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            }));
            let name = id.replace(['.', '-'], "_");
            assert!(
                !receipt
                    .iter()
                    .any(|v: &serde_json::Value| v["name"] == name),
                "duplicate library {name}"
            );
            let temp = root.join(&name);
            let generated = shim::ensure_shim(&spec, &temp, &svh).unwrap();
            assert!(spec.extension_type.is_some());
            table += &format!("'{}'={{path='{}'}}\n", spec.package_name, project);
            examples += &format!(
                "[[example]]\nname='{name}'\npath='{name}/shim/src/lib.rs'\ncrate-type=['cdylib']\n"
            );
            if let Some(patch) = doc.get("patch") {
                let mut t = toml::Table::new();
                t.insert("patch".into(), patch.clone());
                examples += &toml::to_string(&t).unwrap();
            }
            receipt.push(serde_json::json!({"project":project,"name":name,"id":id,"version":doc["package"]["version"].as_str().unwrap(),"label":meta["label"].as_str().unwrap(),"source":generated}));
        }
        fs::write(root.join("Cargo.toml"), table + &examples).unwrap();
        fs::write(
            root.join("receipt.json"),
            serde_json::to_string_pretty(&receipt).unwrap(),
        )
        .unwrap();
        let edges = plan::write_plan(root, &manifest, &sdk.deps, &root.join("plan.txt")).unwrap();
        println!("SDK {svh}, {} extensions, {edges} edges", receipt.len());
        assert!(edges > 0);
        fs::write(
            root.join("links.txt"),
            plan::read_link_paths(&sdk.manifest).join(";"),
        )
        .unwrap();
    } else if op == "stage" {
        for p in &args[4..] {
            let data = fs::read(p).unwrap();
            let v = jackdaw_package::verify_bytes(&data).unwrap();
            let dir = sdkroot.join("extensions");
            let target = dir.join(&v.manifest.id).join(&v.manifest.version);
            assert!(!target.exists(), "destination already occupied");
            let ext = jackdaw_package::stage_bundled(&dir, &data).unwrap();
            linkage::verify_linkage(&ext.library_path, &svh).unwrap();
            println!(
                "Installed {} {} {}",
                ext.manifest.id,
                ext.manifest.version,
                ext.library_path.display()
            );
        }
    } else {
        panic!("unexpected operation")
    }
}
