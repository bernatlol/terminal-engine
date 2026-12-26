//! Keys that come from somebody else must not be able to share one hash: each look-up in a dictionary
//! or a set would then walk them all, and a few thousand of them stall a program.

use std::collections::HashSet;

use tern_lang::{SharedBuffer, Vm};

/// What the script prints in a machine that `prepare` set up.
fn run(prepare: impl FnOnce(&mut Vm), script: &str) -> String {
    let output = SharedBuffer::default();
    let mut vm = Vm::new(Box::new(output.clone()));
    prepare(&mut vm);
    let module = tern_lang::parse(script, "keys.tern").expect("a script");
    let program = tern_lang::compile(&module).expect("compiles");
    vm.run(&program, "keys.tern", script).expect("runs");
    output.text()
}

/// Texts of 16 bytes that a hash without a key, made of rotations and multiplications by a known
/// number, gives one value: the second half of each undoes what the first half did.
fn texts_that_collide(count: usize) -> Vec<String> {
    const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;
    (0u64..)
        .filter_map(|i| {
            let first = format!("{i:08}");
            let word = u64::from_le_bytes(first.as_bytes().try_into().expect("8 bytes"));
            let state = (16u64.rotate_left(5) ^ word).wrapping_mul(K);
            let second = state.rotate_left(5).to_le_bytes();
            let printable = second
                .iter()
                .all(|&b| (b' '..=b'~').contains(&b) && b != b'"' && b != b'\\');
            printable.then(|| first + std::str::from_utf8(&second).expect("ASCII"))
        })
        .take(count)
        .collect()
}

/// Pairs of integers whose tuple has one hash in CPython, whose hash of tuples has no secret.
fn pairs_that_collide(count: usize) -> Vec<(i64, i64)> {
    const PRIME_1: u64 = 11_400_714_785_074_694_791;
    const PRIME_2: u64 = 14_029_467_366_897_019_727;
    const PRIME_5: u64 = 2_870_177_450_012_600_261;
    let inverse = |odd: u64| {
        (0..6).fold(1u64, |x, _| {
            x.wrapping_mul(2u64.wrapping_sub(odd.wrapping_mul(x)))
        })
    };
    let round = |acc: u64, lane: u64| {
        acc.wrapping_add(lane.wrapping_mul(PRIME_2))
            .rotate_left(31)
            .wrapping_mul(PRIME_1)
    };
    let target = 12_345u64;
    (0i64..)
        .filter_map(|a| {
            let second = target
                .wrapping_mul(inverse(PRIME_1))
                .rotate_right(31)
                .wrapping_sub(round(PRIME_5, a as u64))
                .wrapping_mul(inverse(PRIME_2)) as i64;
            // An integer is its own hash below this, but for -1.
            let own_hash = second.unsigned_abs() < (1 << 61) - 1 && second != -1;
            own_hash.then_some((a, second))
        })
        .take(count)
        .collect()
}

fn count_hashes(prepare: impl FnOnce(&mut Vm), keys: &str) -> usize {
    let script = format!("print(len({{hash(k) for k in [{keys}]}}))\n");
    run(prepare, &script).trim().parse().expect("a number")
}

#[test]
fn texts_made_to_collide_hash_apart() {
    let keys = texts_that_collide(300);
    assert_eq!(keys.iter().collect::<HashSet<_>>().len(), 300);
    let list: Vec<String> = keys.iter().map(|k| format!("\"{k}\"")).collect();
    let list = list.join(", ");
    assert_eq!(count_hashes(|_| {}, &list), 300);
    assert_eq!(count_hashes(|vm| vm.set_hash_seed(0), &list), 300);
}

#[test]
fn a_program_that_takes_data_from_others_hashes_tuples_apart() {
    let pairs = pairs_that_collide(300);
    let list: Vec<String> = pairs.iter().map(|(a, b)| format!("({a}, {b})")).collect();
    let list = list.join(", ");
    // As CPython does, and as sets of tuples are ordered.
    assert_eq!(count_hashes(|_| {}, &list), 1);
    assert_eq!(count_hashes(Vm::salt_tuple_hashes, &list), 300);

    // Equal keys are still one key, however deep and in whatever container.
    let script = "\
d = {(1, (2.0, 'a')): 'x', frozenset([(1, 2), (3, 4)]): 'y', slice(1, 2): 'z'}
print(d[(1.0, (2, 'a'))], d[frozenset([(3, 4), (1, 2)])], d[slice(1, 2)])
print(hash((1, 2)) == hash((1.0, 2.0)), len({(1, 2), (1, 2), (2, 1)}))
";
    assert_eq!(run(Vm::salt_tuple_hashes, script), "x y z\nTrue 2\n");
}

#[test]
fn a_seed_gives_sets_of_text_one_order() {
    let script = "print(list({f'name{i}' for i in range(40)}), hash('name'))\n";
    let first = run(|vm| vm.set_hash_seed(7), script);
    assert_eq!(first, run(|vm| vm.set_hash_seed(7), script));
    assert_ne!(first, run(|vm| vm.set_hash_seed(8), script));
}
