//! What a drawn component remembers that is not in the surface and not in its data model.
//!
//! Which menu is open, which row the pointer is on, where a list is scrolled to: a reader makes
//! these and no payload carries them. A component asks for its own cell by its scoped key and by
//! the type it stores, so two components never share one, and a component that an edition adds
//! needs no field here.
//!
//! **A render may ask and never allocates twice.** [`Transient::of`] creates a cell on the first
//! ask and returns the same one after that. `Live` prunes the cells when a component goes.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

type Cells = HashMap<(String, TypeId), Rc<dyn Any>>;

/// The interface state of one surface, by scoped key and type. A clone is the same store.
#[derive(Clone, Default)]
pub struct Transient(Rc<RefCell<Cells>>);

impl Transient {
    /// The cell of this component, made with `T::default()` on the first ask.
    pub fn of<T: Default + 'static>(&self, key: &str) -> Rc<T> {
        let mut cells = self.0.borrow_mut();
        cells
            .entry((key.to_string(), TypeId::of::<T>()))
            .or_insert_with(|| Rc::new(T::default()))
            .clone()
            .downcast::<T>()
            .unwrap_or_default()
    }

    /// Forget the cells whose scoped key the predicate refuses.
    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        self.0.borrow_mut().retain(|(key, _), _| keep(key));
    }

    /// How many cells are held.
    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A value derived from the surface, kept until the surface's revision moves, or for longer.
///
/// A chart parses its series once for each change, not once for each frame ([`Memo::get`]). A revision
/// moves with every change of the surface, and most of them are about another component. So what is
/// dear to make also knows what it was made from ([`Memo::get_from`]): a clock beside a table does not
/// sort the table.
pub struct Memo<T>(RefCell<Option<(u64, Rc<T>)>>);

impl<T> Default for Memo<T> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<T> Memo<T> {
    pub fn get(&self, revision: u64, make: impl FnOnce() -> T) -> Rc<T> {
        if let Some((held, value)) = self.0.borrow().as_ref()
            && *held == revision
        {
            return value.clone();
        }
        let value = Rc::new(make());
        *self.0.borrow_mut() = Some((revision, value.clone()));
        value
    }

    /// The same, but at a new revision the held value stays when `same` says that it shows what the
    /// surface has now.
    pub fn get_from(
        &self,
        revision: u64,
        same: impl FnOnce(&T) -> bool,
        make: impl FnOnce() -> T,
    ) -> Rc<T> {
        if let Some((at, value)) = self.0.borrow_mut().as_mut()
            && (*at == revision || same(value))
        {
            *at = revision;
            return value.clone();
        }
        self.forget();
        self.get(revision, make)
    }

    /// Make the next [`Memo::get`] compute again.
    pub fn forget(&self) {
        *self.0.borrow_mut() = None;
    }
}
