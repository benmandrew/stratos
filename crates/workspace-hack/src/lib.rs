//! Holds no code. Its dependencies' features keep every workspace build on
//! one feature set; see `Cargo.toml`. The `use` lines mark each dependency
//! as used, for Cargo's `unused_dependencies` lint.

use getrandom as _;
use memchr as _;
use rand as _;
use regex_automata as _;
use regex_syntax as _;
use rustix as _;
