use rustriva_transfer::{
    Destination, Error, Policy,
    receive::{Category, Chunk, Transfer, assemble},
};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use tempfile::tempdir;

const SOURCE: &[u8] = include_bytes!("../../../fixtures/favorites.html");

fn header() -> Transfer {
    Transfer {
        source: 1,
        capture: 2,
        category: Category::Favorites,
        version: 1,
        total_bytes: SOURCE.len(),
        total_chunks: 2,
        digest: Sha256::digest(SOURCE).into(),
    }
}

fn first() -> Chunk<'static> {
    Chunk {
        transfer: header(),
        index: 0,
        bytes: &SOURCE[..64],
    }
}

fn last() -> Chunk<'static> {
    Chunk {
        transfer: header(),
        index: 1,
        bytes: &SOURCE[64..],
    }
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

#[test]
fn out_of_order_capture_accepts_one_identical_retry_and_previews_immutable_bytes() {
    let dir = tempdir().unwrap();
    let data = assemble(header(), [last(), first(), first()], deadline()).unwrap();
    assert_eq!(data, SOURCE);
    let plan = Destination::preview_at(&dir, 1, Some(&data), None, Policy::default()).unwrap();
    assert_eq!(plan.preview().favorites, 4);
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn v10_bad_chunk_mixed_capture_or_incomplete_delivery_never_reaches_a_writer() {
    let dir = tempdir().unwrap();
    let mut dest = Destination::open(&dir, 1).unwrap();
    for parts in [
        vec![
            first(),
            Chunk {
                bytes: b"conflicting",
                ..first()
            },
            last(),
        ],
        vec![first(), last(), last(), last()],
        vec![first(), Chunk { index: 2, ..last() }],
        vec![
            first(),
            Chunk {
                transfer: Transfer {
                    capture: 3,
                    ..header()
                },
                ..last()
            },
        ],
        vec![
            first(),
            Chunk {
                transfer: Transfer {
                    category: Category::Session,
                    ..header()
                },
                ..last()
            },
        ],
        vec![
            first(),
            Chunk {
                bytes: &SOURCE[63..],
                ..last()
            },
        ],
        vec![
            first(),
            Chunk {
                bytes: &SOURCE[65..],
                ..last()
            },
        ],
        vec![
            first(),
            Chunk {
                bytes: &SOURCE[63..SOURCE.len() - 1],
                ..last()
            },
        ],
        vec![last()],
        vec![Chunk {
            bytes: SOURCE,
            ..first()
        }],
    ] {
        let result = assemble(header(), parts, deadline()).and_then(|bytes| {
            let plan = dest.plan(Some(&bytes), None, Policy::default())?;
            dest.apply(&plan, plan.fingerprint(), false, Policy::default())
        });
        assert_eq!(result, Err(Error::Invalid));
    }
    assert_eq!(
        assemble(header(), [first(), last()], Instant::now()),
        Err(Error::Expired)
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}
