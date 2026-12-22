//! Pure PSO wire-format code: framing, legacy ciphers, message codecs.
//! No I/O; every decoder validates sizes and never panics on input.

pub mod cipher;
pub mod gc;
pub mod gc_card;
pub mod gc_char;
pub mod gc_game;
pub mod gc_lobby;
pub mod gc_quest;
pub mod gc_subcmd;
pub mod gc_sync;
pub mod gc_trade;
pub mod header;
pub mod prs;
