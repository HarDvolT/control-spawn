fn main() {
    // Pictures and font go into the program, so it is one file.
    let config = slint_build::CompilerConfiguration::new().embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/main.slint", config).expect("the window doesn't compile");
}
