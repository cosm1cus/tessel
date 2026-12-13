//! tessel-shell — бар, док, лаунчер і трей. Запускається ядром.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tessel::shell::main();
}
