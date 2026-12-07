//! What a running game needs, wherever it runs: drawing a scene ([`frame`]), the game loop of
//! a built game ([`game`]) and building games ([`export`]). The editor's Game view and the
//! player both draw through [`frame`], so a game looks the same in both.

pub mod capture;
pub mod export;
pub mod frame;
pub mod framegen;
pub mod game;
pub mod gamepad;
pub mod loading;
pub mod locale;
pub mod navigation;
pub mod occlusion;
pub mod splash;
pub mod splines;
pub mod terrain;
pub mod text;
pub mod text3d;
pub mod ui;
pub mod ui_line;

pub use game::Game;
pub use gamepad::Gamepads;
