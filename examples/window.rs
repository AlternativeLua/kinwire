//! Looks at the window without opening it: see `src/gui/preview.rs`.

fn main() -> anyhow::Result<()> {
    kinwire::gui::preview::run(std::env::args().skip(1))
}
