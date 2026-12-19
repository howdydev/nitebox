//! Keep list models alive across renders.
//!
//! The render functions build a fresh view struct each time something
//! changes, often on every key press. A brand-new `ModelRc` makes Slint throw
//! away every item of the list it feeds (cards, keys, episodes, cast) and
//! build them again, which is slow on TV boxes. `keep` copies the new rows
//! into the model that is already on screen instead, touching only the rows
//! that changed, and hands back that same model, so an unchanged list costs
//! nothing and the UI keeps its items.

use slint::{Model, ModelRc, VecModel};

/// Put the rows of `new` into `old` (when `old` is one of our `VecModel`s)
/// and return `old`; otherwise return `new` as it is.
pub fn keep<T: Clone + PartialEq + 'static>(old: &ModelRc<T>, new: ModelRc<T>) -> ModelRc<T> {
    let Some(target) = old.as_any().downcast_ref::<VecModel<T>>() else {
        return new;
    };
    if old == &new {
        return new;
    }
    sync(target, new.iter());
    old.clone()
}

/// Like `keep`, for rows that hold a list of their own (the search grid's
/// lines of cards): each row's inner list is kept as well.
pub fn keep_nested<T, U>(
    old: &ModelRc<T>,
    new: ModelRc<T>,
    inner: impl Fn(&mut T) -> &mut ModelRc<U>,
) -> ModelRc<T>
where
    T: Clone + PartialEq + 'static,
    U: Clone + PartialEq + 'static,
{
    let Some(target) = old.as_any().downcast_ref::<VecModel<T>>() else {
        return new;
    };
    if old == &new {
        return new;
    }
    let rows = new.iter().enumerate().map(|(i, mut row)| {
        if let Some(mut prev) = target.row_data(i) {
            let fresh = std::mem::take(inner(&mut row));
            *inner(&mut row) = keep(inner(&mut prev), fresh);
        }
        row
    });
    sync(target, rows);
    old.clone()
}

/// Make `target` hold exactly `rows`, writing only rows that differ.
fn sync<T: Clone + PartialEq + 'static>(target: &VecModel<T>, rows: impl Iterator<Item = T>) {
    let before = target.row_count();
    let mut n = 0;
    for row in rows {
        if n < before {
            if target.row_data(n).as_ref() != Some(&row) {
                target.set_row_data(n, row);
            }
        } else {
            target.push(row);
        }
        n += 1;
    }
    for i in (n..before).rev() {
        target.remove(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_model_and_its_rows() {
        let old: ModelRc<i32> = ModelRc::new(VecModel::from(vec![1, 2, 3]));
        let out = keep(&old, ModelRc::new(VecModel::from(vec![1, 5])));
        assert!(out == old);
        assert_eq!(out.iter().collect::<Vec<_>>(), vec![1, 5]);
        let out = keep(&old, ModelRc::new(VecModel::from(vec![1, 5, 6, 7])));
        assert_eq!(out.iter().collect::<Vec<_>>(), vec![1, 5, 6, 7]);
    }

    #[test]
    fn empty_default_model_is_replaced() {
        let old: ModelRc<i32> = ModelRc::default();
        let new = ModelRc::new(VecModel::from(vec![1]));
        assert!(keep(&old, new.clone()) == new);
    }
}
