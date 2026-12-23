//! A DAB+ receiver (ETSI EN 300 401, TS 102 563): IQ samples of one ensemble at 2.048 MHz
//! → its services' audio access units.

#![forbid(unsafe_code)]

pub mod channels;
pub mod charset;
pub mod codes;
pub mod dabplus;
pub mod fft;
pub mod fic;
pub mod hub;
pub mod latm;
pub mod msc;
pub mod ofdm;
pub mod pad;
pub mod rs;
pub mod rtl;
pub mod sweep;
pub mod tables;
pub mod viterbi;
