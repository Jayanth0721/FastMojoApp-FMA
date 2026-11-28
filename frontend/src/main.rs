mod api;
mod app;
mod components;
mod pages;

use app::App;

fn main() {
    #[cfg(target_arch = "wasm32")]
    {
        console_error_panic_hook::set_once();
    }
    dioxus::launch(App);
}
