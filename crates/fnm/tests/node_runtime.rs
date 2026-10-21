#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;

#[test]
fn selected_installation_supplies_node_for_npm_and_npx() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for (name, body) in [
        ("node", "#!/bin/sh\nprintf 'v99.0.1\\n'\n"),
        ("npm", "#!/bin/sh\nexec node --version\n"),
        ("npx", "#!/bin/sh\nexec node --version\n"),
    ] {
        let path = bin.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    for path in [root.path().to_path_buf(), bin.clone(), bin.join("node")] {
        let runtime = fnm::inspect_node_runtime(path).unwrap();
        assert_eq!(runtime.version, "v99.0.1");
        assert_eq!(runtime.npx_version, "v99.0.1");
        assert_eq!(runtime.node_path, bin.join("node"));
    }
    std::fs::remove_file(bin.join("npm")).unwrap();
    assert!(fnm::inspect_node_runtime(root.path()).is_err());
}
