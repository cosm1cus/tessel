//! tessel-dmenu — рядки зі stdin → вибір у вікні лаунчера → stdout (як `wofi --dmenu`).
//! Консольна програма (щоб працювали канали в PowerShell / cmd); ядро Tessel не потрібне.

fn main() {
    std::process::exit(tessel::shell::dmenu::run());
}
