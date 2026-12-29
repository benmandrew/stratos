//! Bastion's strategy: the shared economy and army layers.

use super::Brain;

pub(super) fn plan(b: &mut Brain) {
    b.economy();
    b.army();
}
