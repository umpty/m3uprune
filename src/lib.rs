//! Finds dead and double channels in an IPTV playlist without breaking the
//! limits of the provider.
#![forbid(unsafe_code)]

pub mod account;
pub mod address;
pub mod answer;
pub mod check;
pub mod cli;
pub mod console;
pub mod doubles;
pub mod hls;
pub mod lane;
pub mod media;
pub mod network;
pub mod playlist;
pub mod probe;
pub mod report;
pub mod request;
pub mod store;
pub mod text;
pub mod verdict;
