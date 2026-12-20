//! Horizon on the PlayStation 4. Elsewhere this starts the plain game.
#![forbid(unsafe_code)]

static GAME_IDENTITY: [u8; horizon_game::GAME_IDENTITY.len()] = horizon_game::GAME_IDENTITY;

fn main() {
    horizon_game::run_main(|| {
        std::hint::black_box(&GAME_IDENTITY);
        horizon_ps4_app::register();
        #[cfg(target_vendor = "sony")]
        horizon_game::main_ps4(horizon_ps4_app::refresh);
        #[cfg(not(target_vendor = "sony"))]
        horizon_game::main();
    });
}
