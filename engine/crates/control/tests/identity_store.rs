//! The identity store against a real Postgres, each test in its own schema.
//!
//! `#[ignore]`d because it needs Postgres; `make test-integration` runs it.

mod support;

use chrono::{Duration, Utc};
use control::identity::role::Role;
use control::identity::secret::{digest, new_secret};
use control::identity::store::{self, StoreError};
use support::isolated;

const HASH: &str =
    "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0$aGFzaGhhc2hoYXNoaGFzaGhhc2hoYXNoaGFzaGhhc2g";

#[tokio::test]
#[ignore = "needs the compose database"]
async fn email_is_one_account_however_it_is_spelled() {
    let t = isolated().await;
    let u = store::create_user(&t.db, " Ana@Plant.Example ", "Ana", Role::Editor, HASH)
        .await
        .expect("create");
    assert_eq!(u.email, "ana@plant.example");

    let found = store::password_hash_for(&t.db, "ana@plant.example")
        .await
        .expect("query");
    assert_eq!(found.map(|(u, _)| u.id), Some(u.id));
    let found = store::password_hash_for(&t.db, "  ANA@plant.EXAMPLE")
        .await
        .expect("query");
    assert!(
        found.is_some(),
        "a differently spelled email did not find the account"
    );

    let again = store::create_user(&t.db, "ANA@plant.example", "Ana 2", Role::Viewer, HASH).await;
    assert!(matches!(again, Err(StoreError::Duplicate)), "{again:?}");
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_disabled_users_session_resolves_to_nobody() {
    let t = isolated().await;
    let u = store::create_user(&t.db, "bo@plant.example", "Bo", Role::Editor, HASH)
        .await
        .unwrap();
    let secret = new_secret();
    store::create_session(
        &t.db,
        u.id,
        &digest(&secret),
        Utc::now() + Duration::hours(1),
    )
    .await
    .unwrap();
    let now = Utc::now();
    let who = store::user_for_session(&t.db, &digest(&secret), now)
        .await
        .unwrap();
    assert_eq!(who.map(|u| u.id), Some(u.id));

    store::update_user(&t.db, u.id, None, Some(true), None)
        .await
        .unwrap();
    let who = store::user_for_session(&t.db, &digest(&secret), now)
        .await
        .unwrap();
    assert!(who.is_none(), "a disabled user's session still resolved");
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_expired_session_resolves_to_nobody() {
    let t = isolated().await;
    let u = store::create_user(&t.db, "cy@plant.example", "Cy", Role::Viewer, HASH)
        .await
        .unwrap();
    let secret = new_secret();
    store::create_session(
        &t.db,
        u.id,
        &digest(&secret),
        Utc::now() - Duration::seconds(1),
    )
    .await
    .unwrap();
    let who = store::user_for_session(&t.db, &digest(&secret), Utc::now())
        .await
        .unwrap();
    assert!(who.is_none(), "an expired session resolved");
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_last_admin_cannot_be_demoted_or_disabled() {
    let t = isolated().await;
    let a = store::create_user(&t.db, "admin@plant.example", "A", Role::Admin, HASH)
        .await
        .unwrap();
    let demote = store::update_user(&t.db, a.id, Some(Role::Editor), None, None).await;
    assert!(matches!(demote, Err(StoreError::LastAdmin)), "{demote:?}");
    let disable = store::update_user(&t.db, a.id, None, Some(true), None).await;
    assert!(matches!(disable, Err(StoreError::LastAdmin)), "{disable:?}");
    // Renaming the last admin changes nothing about who can administer.
    store::update_user(&t.db, a.id, None, None, Some("Admin A"))
        .await
        .expect("a rename is not a demotion");

    store::create_user(&t.db, "second@plant.example", "B", Role::Admin, HASH)
        .await
        .unwrap();
    let demote = store::update_user(&t.db, a.id, Some(Role::Editor), None, None)
        .await
        .expect("with a second admin the first can be demoted");
    assert_eq!(demote.role, Role::Editor);
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_disabled_admin_does_not_count_as_the_other_admin() {
    let t = isolated().await;
    let a = store::create_user(&t.db, "a@plant.example", "A", Role::Admin, HASH)
        .await
        .unwrap();
    let b = store::create_user(&t.db, "b@plant.example", "B", Role::Admin, HASH)
        .await
        .unwrap();
    store::update_user(&t.db, b.id, None, Some(true), None)
        .await
        .unwrap();
    let demote = store::update_user(&t.db, a.id, Some(Role::Viewer), None, None).await;
    assert!(matches!(demote, Err(StoreError::LastAdmin)), "{demote:?}");
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn updating_someone_who_does_not_exist_is_not_found() {
    let t = isolated().await;
    let r = store::update_user(&t.db, 999_999, Some(Role::Viewer), None, None).await;
    assert!(matches!(r, Err(StoreError::NotFound)), "{r:?}");
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn setting_a_password_ends_every_session() {
    let t = isolated().await;
    let u = store::create_user(&t.db, "di@plant.example", "Di", Role::Viewer, HASH)
        .await
        .unwrap();
    let (s1, s2) = (new_secret(), new_secret());
    for s in [&s1, &s2] {
        store::create_session(&t.db, u.id, &digest(s), Utc::now() + Duration::hours(1))
            .await
            .unwrap();
    }
    store::set_password(&t.db, u.id, HASH).await.unwrap();
    for s in [&s1, &s2] {
        let who = store::user_for_session(&t.db, &digest(s), Utc::now())
            .await
            .unwrap();
        assert!(who.is_none(), "a session outlived the password change");
    }
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_first_admin_can_be_created_once() {
    let t = isolated().await;
    assert_eq!(store::user_count(&t.db).await.unwrap(), 0);
    let first = store::create_first_admin(&t.db, "Root@Plant.Example", "Root", HASH)
        .await
        .expect("the first admin");
    assert_eq!(
        (first.role, first.email.as_str()),
        (Role::Admin, "root@plant.example")
    );
    let second = store::create_first_admin(&t.db, "other@plant.example", "Other", HASH).await;
    assert!(matches!(second, Err(StoreError::Duplicate)), "{second:?}");
    assert_eq!(store::user_count(&t.db).await.unwrap(), 1);
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_revoked_token_resolves_to_nothing() {
    let t = isolated().await;
    let secret = new_secret();
    let tok = store::create_token(
        &t.db,
        "historian-export",
        Role::Viewer,
        &digest(&secret),
        "user:1:a@b",
    )
    .await
    .unwrap();
    let found = store::token_for(&t.db, &digest(&secret)).await.unwrap();
    assert_eq!(found.as_ref().map(|t| t.id), Some(tok.id));
    assert!(
        found.unwrap().last_used.is_some(),
        "using a token did not record it"
    );

    assert!(store::list_tokens(&t.db)
        .await
        .unwrap()
        .iter()
        .any(|x| x.id == tok.id && !x.revoked));
    store::revoke_token(&t.db, tok.id).await.unwrap();
    assert!(store::token_for(&t.db, &digest(&secret))
        .await
        .unwrap()
        .is_none());
    assert!(store::list_tokens(&t.db)
        .await
        .unwrap()
        .iter()
        .any(|x| x.id == tok.id && x.revoked));
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_signed_out_session_resolves_to_nobody() {
    let t = isolated().await;
    let u = store::create_user(&t.db, "ed@plant.example", "Ed", Role::Viewer, HASH)
        .await
        .unwrap();
    let s = new_secret();
    store::create_session(&t.db, u.id, &digest(&s), Utc::now() + Duration::hours(1))
        .await
        .unwrap();
    store::delete_session(&t.db, &digest(&s)).await.unwrap();
    assert!(store::user_for_session(&t.db, &digest(&s), Utc::now())
        .await
        .unwrap()
        .is_none());
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn two_setups_at_once_make_one_admin() {
    // Deterministic, not lucky: the first setup is held open inside a
    // transaction while the second runs, which is the window a real race has.
    let t = isolated().await;
    let a = support::second_connection(&t).await;
    let b = std::sync::Arc::new(support::second_connection(&t).await);
    a.batch_execute("BEGIN").await.unwrap();
    store::create_first_admin(&a, "first@plant.example", "First", HASH)
        .await
        .expect("the first setup, uncommitted");
    let racer = {
        let b = std::sync::Arc::clone(&b);
        tokio::spawn(async move {
            store::create_first_admin(&b, "second@plant.example", "Second", HASH).await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    a.batch_execute("COMMIT").await.unwrap();
    let second = racer.await.unwrap();
    assert!(matches!(second, Err(StoreError::Duplicate)), "{second:?}");
    assert_eq!(
        store::user_count(&t.db).await.unwrap(),
        1,
        "two first admins"
    );
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn accounts_made_before_setup_do_not_complete_it_unless_one_is_an_admin() {
    // A script with the bootstrap token can add people before anyone opens
    // the console; that must not leave an install nobody can administer.
    let t = isolated().await;
    store::create_user(&t.db, "early@plant.example", "Early", Role::Viewer, HASH)
        .await
        .unwrap();
    assert!(
        store::setup_needed(&t.db).await.unwrap(),
        "a viewer closed setup"
    );
    let first = store::create_first_admin(&t.db, "root@plant.example", "Root", HASH).await;
    assert!(first.is_ok(), "{first:?}");
    assert!(!store::setup_needed(&t.db).await.unwrap());

    let t2 = isolated().await;
    store::create_user(&t2.db, "boss@plant.example", "Boss", Role::Admin, HASH)
        .await
        .unwrap();
    assert!(
        !store::setup_needed(&t2.db).await.unwrap(),
        "an existing admin left setup open"
    );
    let again = store::create_first_admin(&t2.db, "x@plant.example", "X", HASH).await;
    assert!(matches!(again, Err(StoreError::Duplicate)), "{again:?}");
    t.drop_schema().await;
    t2.drop_schema().await;
}
