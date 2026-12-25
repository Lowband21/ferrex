//! Two people change the same thing. The server refuses whoever saves last,
//! and their form then goes on from what the other one made of it.

/// What nobody touched here becomes what it is `now`.
pub(crate) fn follow<T: PartialEq>(mine: &mut T, was: &T, now: T) {
    if mine == was {
        *mine = now;
    }
}

/// The same for each entry of a list: what the other one added or took away
/// is added or taken away here too.
pub(crate) fn merged<T, All>(mine: All, was: &[T], now: &[T]) -> All
where
    T: Clone + PartialEq,
    All: IntoIterator<Item = T> + FromIterator<T>,
{
    let stays = |one: &T| now.contains(one) || !was.contains(one);
    let mut all: Vec<T> = mine.into_iter().filter(stays).collect();
    for one in now {
        if !was.contains(one) && !all.contains(one) {
            all.push(one.clone());
        }
    }
    all.into_iter().collect()
}
