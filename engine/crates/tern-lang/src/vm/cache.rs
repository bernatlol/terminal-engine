//! Inline caches of attribute access. Each attribute name of a code object has a [`Site`] that
//! remembers what the last lookup found, so that running it again costs a few comparisons.
//!
//! What a site remembers about a class is what the class and its ancestors define under the name.
//! The entry is good while the class is the same one (classes have numbers that are never used
//! twice) and no class anywhere has had that name written or deleted since (the names have an
//! epoch). So nothing has to know the subclasses of a class, and a value that an entry holds is
//! alive whenever the entry is good: it is still in the class that an object in use belongs to.
//!
//! The attributes of an object are found by name; a site also remembers the position where the name
//! was last, and checks that it is still there.

use std::cell::Cell;
use std::rc::Rc;

use super::Vm;
use super::class::{Layout, Symbol};
use super::error::VmResult;
use super::methods::{find_method, is_class_method};
use super::object::{Object, TypeId};
use super::special::Special;
use super::value::{Native, Value};

/// What the class of an object has under a name.
#[derive(Clone, Copy, Debug)]
enum Found {
    Nothing,
    /// A function, which is bound to the object unless the object has the name itself.
    Method(Value),
    /// Anything else that the object's own attribute goes before.
    Other(Value),
    /// A property goes before the object's own attributes: the long way handles it.
    Property,
}

/// A number that no class has: that of an empty site.
const EMPTY: u64 = u64::MAX;

/// The cells are apart so that a hit writes nothing.
#[derive(Debug)]
struct Load {
    class: Cell<u64>,
    epoch: Cell<u64>,
    found: Cell<Found>,
    /// Where the name was among the attributes of the last object.
    position: Cell<u32>,
}

#[derive(Clone, Copy, Debug)]
struct Store {
    class: u64,
    epoch: u64,
    /// Whether storing is writing to the dictionary of the object: no `__setattr__` and no
    /// property.
    plain: bool,
    position: u32,
}

/// One attribute name of a code object.
#[derive(Debug)]
pub struct Site {
    symbol: Symbol,
    /// Names that start with two underscores can mean something of their own: they are always
    /// looked up in full.
    cacheable: bool,
    load: Load,
    store: Cell<Store>,
    /// The method that a built-in type has under the name. Built-in types never change.
    method: Cell<Option<(TypeId, &'static Native)>>,
}

impl Site {
    pub fn new(symbol: Symbol, name: &Rc<str>) -> Site {
        Site {
            symbol,
            cacheable: !name.starts_with("__"),
            load: Load {
                class: Cell::new(EMPTY),
                epoch: Cell::new(0),
                found: Cell::new(Found::Nothing),
                position: Cell::new(0),
            },
            store: Cell::new(Store {
                class: EMPTY,
                epoch: 0,
                plain: false,
                position: 0,
            }),
            method: Cell::new(None),
        }
    }
}

impl Vm {
    /// What `object.name` is, found through the cache of the site: a callable and the object to
    /// pass to it first, or `Undefined`. `None` when it has to be looked up in full.
    pub(super) fn cached_member(
        &mut self,
        object: Value,
        site: &Site,
        name: &str,
    ) -> VmResult<Option<(Value, Value)>> {
        if !site.cacheable {
            return Ok(None);
        }
        let instance = match self.heap.object(object) {
            Some(Object::Instance(instance)) => instance,
            Some(Object::Class(_) | Object::Super(_)) => return Ok(None),
            _ => return Ok(self.cached_built_in_method(object, site, name)),
        };
        if instance.exc.is_some() {
            return Ok(None);
        }
        let class = instance.class;
        let number = self.class(class).number;
        let epoch = self.symbols.epoch(site.symbol);
        let load = &site.load;
        if load.class.get() != number || load.epoch.get() != epoch {
            // A built-in class has no number of its own, and its objects no attributes.
            if number == 0 {
                return Ok(None);
            }
            let found = match self.class_lookup(class, site.symbol) {
                None => Found::Nothing,
                Some(member) => match self.heap.object(member) {
                    Some(Object::Function(_)) => Found::Method(member),
                    Some(&Object::MethodDescriptor {
                        native, class: of, ..
                    }) if self.is_subclass(class, of) => Found::Method(Value::Native(native)),
                    // A method of another native class is an error, and a hook runs when the
                    // object does not have the name: the long way.
                    Some(Object::MethodDescriptor { .. }) => Found::Property,
                    _ if self.bind_hook(member).is_some() => Found::Property,
                    Some(Object::Property(_)) => Found::Property,
                    _ => Found::Other(member),
                },
            };
            load.class.set(number);
            load.epoch.set(epoch);
            load.found.set(found);
        }
        let found = load.found.get();
        if matches!(found, Found::Property) {
            return Ok(None);
        }
        let mut position = load.position.get();
        let own = instance.attrs.get_at(site.symbol, &mut position);
        if position != load.position.get() {
            load.position.set(position);
        }
        Ok(match (own, found) {
            (Some(value), _) => Some((value, Value::Undefined)),
            (None, Found::Method(function)) => Some((function, object)),
            (None, Found::Other(member)) => Some(self.bind_member(member, object, class)?),
            // `__getattr__`, a method of `object`, or an error.
            (None, Found::Nothing | Found::Property) => None,
        })
    }

    fn cached_built_in_method(
        &mut self,
        object: Value,
        site: &Site,
        name: &str,
    ) -> Option<(Value, Value)> {
        let id = match self.type_of(object) {
            // `bool` inherits from `int`.
            TypeId::Bool => TypeId::Int,
            id => id,
        };
        if let Some((cached, method)) = site.method.get()
            && cached == id
        {
            return Some((Value::Native(method), object));
        }
        let method = find_method(id, name)?;
        // A class method does not receive the object: leave it to the long way.
        if is_class_method(id, name) {
            return None;
        }
        site.method.set(Some((id, method)));
        Some((Value::Native(method), object))
    }

    /// `object.name = value` through the cache of the site, when it is no more than writing to the
    /// dictionary of the object. False when it has to be done in full.
    pub(super) fn cached_store(&mut self, object: Value, site: &Site, value: Value) -> bool {
        if !site.cacheable {
            return false;
        }
        let class = match self.heap.object(object) {
            Some(Object::Instance(instance)) if instance.exc.is_none() => instance.class,
            _ => return false,
        };
        let data = self.class(class);
        // The objects of native classes are written in full: some take no attributes.
        if data.builtin {
            return false;
        }
        // The host may want to know about the objects of its classes.
        if self.attribute_hook.is_some() && matches!(data.layout, Layout::Native(_)) {
            return false;
        }
        let number = data.number;
        // Either name changing in a class makes the sum grow.
        let set_attr = self.special_names[Special::SetAttr as usize];
        let epoch = self.symbols.epoch(site.symbol) + self.symbols.epoch(set_attr);
        let mut entry = site.store.get();
        if entry.class != number || entry.epoch != epoch {
            let property = self.class_lookup(class, site.symbol).is_some_and(|member| {
                matches!(self.heap.object(member), Some(Object::Property(_)))
            });
            entry = Store {
                class: number,
                epoch,
                plain: !property && self.class_special(class, Special::SetAttr).is_none(),
                position: entry.position,
            };
        }
        if !entry.plain {
            site.store.set(entry);
            return false;
        }
        if let Some(instance) = self.instance_mut(object) {
            let grown = instance
                .attrs
                .set_at(site.symbol, value, &mut entry.position);
            if grown != 0 {
                self.heap.grew(grown);
            }
        }
        site.store.set(entry);
        true
    }
}
