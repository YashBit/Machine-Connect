//! Rebuilds `lg-store` whenever a migration changes. `sqlx::migrate!` copies the files
//! in `migrations/` into the binary at compile time, and Cargo can't see them on its
//! own, so without this a changed migration could ship stale.

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
