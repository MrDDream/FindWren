fn main() {
    // En version publiée, FindWren demande les droits administrateur : ils sont nécessaires
    // pour lire directement la MFT et le journal USN des volumes NTFS. En développement
    // (`tauri dev`), on garde le niveau normal pour pouvoir lancer l'application sans élévation ;
    // le moteur se rabat alors sur l'analyse classique des dossiers.
    let release = std::env::var("PROFILE").map(|p| p == "release").unwrap_or(false);
    let manifest =
        if release { include_str!("manifests/admin.manifest") } else { include_str!("manifests/dev.manifest") };
    let windows = tauri_build::WindowsAttributes::new().app_manifest(manifest);
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows)).expect("échec de tauri-build");
}
