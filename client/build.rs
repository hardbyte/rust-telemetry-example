use progenitor::{GenerationSettings, Generator, HooksMode, InterfaceStyle};
use std::process::Command;

fn main() {
    let src = "spec.yaml";
    let file = std::fs::File::open(src).expect("Could not open openapi spec file");

    let spec = serde_yaml::from_reader(file).expect("Could not parse openapi json file");
    let mut settings = GenerationSettings::new();
    settings
        .with_interface(InterfaceStyle::Builder)
        // Fail the build if the crate stops implementing `ClientHooks`, which
        // propagates the trace context.
        .with_hooks(HooksMode::Expected);
    let generator = Generator::build(&settings, &spec).expect("Could not build generator");

    let ast = syn::parse2(generator.generate_sdk().into_stream())
        .expect("Could not parse the generated client");
    let content = format!("#![allow(clippy::all)]\n{}", prettyplease::unparse(&ast));

    let mut out_file = std::path::Path::new("src").to_path_buf();
    out_file.push("generated.rs");

    std::fs::write(&out_file, content).unwrap();

    Command::new("cargo")
        .arg("fmt")
        .output()
        .expect("Failed to cargo fmt");
}
