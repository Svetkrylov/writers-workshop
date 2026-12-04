fn main() {
    #[cfg(windows)]
    {
        let resource = "../packaging/windows/workshop.rc";
        println!("cargo:rerun-if-changed={resource}");
        println!("cargo:rerun-if-changed=../packaging/windows/branding/workshop.ico");
        embed_resource::compile(resource, embed_resource::NONE)
            .manifest_required()
            .expect("Could not embed the Windows icon and version information");
    }
    slint_build::compile("ui/archive.slint").expect("Не удалось собрать интерфейс Slint");
}
