fn main() {
    // L'interface tourne avec les droits de l'utilisateur : l'indexation qui demande les droits
    // administrateur (lecture de la MFT et du journal USN) est faite par le service FindWren.
    // Les fichiers ouverts depuis FindWren le sont donc avec les droits normaux, et le
    // glisser-déposer vers l'Explorateur fonctionne.
    let windows = tauri_build::WindowsAttributes::new().app_manifest(include_str!("manifests/app.manifest"));
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows)).expect("échec de tauri-build");
}
