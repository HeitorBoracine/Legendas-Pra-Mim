// Impede que uma janela de console apareça junto com o app no Windows em release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    sublocalizer_lib::run()
}
