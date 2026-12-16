//! Embeds the application icon in the Windows executable so shortcuts, the
//! taskbar and Explorer show the NexusRust mark.

fn main() {
    #[cfg(target_os = "windows")]
    {
        if let Err(err) = winresource::WindowsResource::new()
            .set_icon("assets/NexusRust.ico")
            .compile()
        {
            println!("cargo:warning=NexusRust icon not embedded: {err}");
        }
    }
}
