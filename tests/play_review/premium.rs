#[path = "../support/store_subscription.rs"]
mod paid_store;
// Complimentary billing rights are verified independently of OTP authentication.

use histae_api_rust::{
    billing::{
        domain::{SubscriptionProvider, SubscriptionView},
        pg::PgBillingRepository,
        store::BillingStore,
        stores::pg::StoreRepository,
    },
    config::SecretString,
    identity::mobile::{
        play_review::NewReviewAccount, store::MobileSessionStore, tokens::TokenService,
    },
    infra::postgres::Database,
    matches::{pg::PgMatchRepository, store::MatchStore},
};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{TestResult, database, remove, review_account, review_sessions, signup_intent};

async fn register_review_account(
    database: &Database,
    tokens: &TokenService,
    account: &NewReviewAccount,
) -> TestResult<Uuid> {
    signup_intent(database, account, true).await?;
    Ok(review_sessions(database)
        .create_review_session(account.clone(), tokens.new_refresh_token()?)
        .await?
        .expect("review signup")
        .user_id)
}

fn assert_complimentary_premium(subscription: &SubscriptionView) {
    assert_eq!(subscription.plan, "premium");
    assert!(subscription.access_granted);
    assert_eq!(subscription.provider, None);
    assert_eq!(subscription.status, None);
    assert_eq!(subscription.billing_period, None);
    assert_eq!(subscription.current_period_ends_at, None);
    assert_eq!(subscription.management_url, None);
}

async fn assert_no_purchase(database: &Database, user_id: Uuid) -> TestResult {
    let stores = StoreRepository::new(database.clone(), SecretString::new("01".repeat(32)));
    assert!(matches!(
        stores
            .purchase_account(histae_api_rust::identity::mobile::MobileActor {
                user_id,
                session_id: Uuid::new_v4(),
                access_expires_at_seconds: u64::MAX
            })
            .await,
        Err(histae_api_rust::billing::stores::StoreError::AlreadySubscribed)
    ));

    let no_billing: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM user_subscription WHERE user_id=$1)
         AND NOT EXISTS (SELECT 1 FROM billing_store_account WHERE user_id=$1)
         AND NOT EXISTS (SELECT 1 FROM billing_store_subscription WHERE user_id=$1)",
    )
    .bind(user_id)
    .fetch_one(database.acquire().await?.as_mut())
    .await?;
    assert!(
        no_billing,
        "complimentary premium never creates a purchase or invoice"
    );
    Ok(())
}

#[tokio::test]
async fn new_and_existing_reviewers_receive_complimentary_premium_without_a_purchase() -> TestResult
{
    let (database, tokens) = database().await?;
    let billing = PgBillingRepository::new(database.clone());
    let sessions = review_sessions(&database);

    for already_registered in [false, true] {
        let account = review_account();
        let result: TestResult = async {
            let user_id = if already_registered {
                // Simulate a reviewer registered before complimentary access was added.
                sqlx::query(
                    "INSERT INTO user_account
                     (user_id,phone_number_hash,phone_number_encrypted,is_review_account)
                     VALUES($1,$2,$3,true)",
                )
                .bind(account.user_id)
                .bind(&account.phone_hash)
                .bind(&account.encrypted_phone)
                .execute(database.acquire().await?.as_mut())
                .await?;
                account.user_id
            } else {
                register_review_account(&database, &tokens, &account).await?
            };

            let now = OffsetDateTime::now_utc();
            let subscription = billing
                .effective_subscription_for_user(user_id, now)
                .await?
                .expect("complimentary premium");
            assert_complimentary_premium(&subscription);

            let quota = PgMatchRepository::new(database.clone())
                .quota_snapshot(user_id, now)
                .await?;
            assert_eq!(quota.plan, "premium");
            assert_eq!(quota.weekly_limit, None);
            assert_eq!(quota.remaining, None);
            assert_no_purchase(&database, user_id).await?;

            let signed_in = sessions
                .create_review_session(account.clone(), tokens.new_refresh_token()?)
                .await?
                .expect("review login");
            assert_eq!(signed_in.user_id, user_id);
            assert_eq!(
                billing
                    .effective_subscription_for_user(user_id, OffsetDateTime::now_utc())
                    .await?
                    .as_ref(),
                Some(&subscription)
            );

            sqlx::query("UPDATE user_account SET is_review_account=false WHERE user_id=$1")
                .bind(user_id)
                .execute(database.acquire().await?.as_mut())
                .await?;
            assert!(
                billing
                    .effective_subscription_for_user(user_id, OffsetDateTime::now_utc())
                    .await?
                    .is_none()
            );
            Ok(())
        }
        .await;
        remove(&database, &account.phone_hash).await?;
        result?;
    }
    Ok(())
}

#[tokio::test]
async fn complimentary_review_access_preserves_real_provider_subscription_history() -> TestResult {
    let (database, tokens) = database().await?;
    let account = review_account();
    let billing = PgBillingRepository::new(database.clone());

    let result: TestResult = async {
        let user_id = register_review_account(&database, &tokens, &account).await?;
        let provider_id = format!("sub_{}", Uuid::new_v4().simple());
        paid_store::grant(&database, user_id, &provider_id).await?;
        let paid = billing
            .effective_subscription_for_user(user_id, OffsetDateTime::now_utc())
            .await?
            .expect("paid subscription");
        assert!(paid.access_granted);
        assert_eq!(paid.provider, Some(SubscriptionProvider::AppStore));

        sqlx::query(
            "UPDATE billing_store_subscription
             SET status='expired',expires_at=clock_timestamp()-INTERVAL '1 day'
             WHERE user_id=$1",
        )
        .bind(user_id)
        .execute(database.acquire().await?.as_mut())
        .await?;
        let complimentary = billing
            .effective_subscription_for_user(user_id, OffsetDateTime::now_utc())
            .await?
            .expect("complimentary fallback");
        assert_complimentary_premium(&complimentary);

        let retained: bool = sqlx::query_scalar(
            "SELECT provider='app_store' AND original_id=$2 AND status='expired'
             AND expires_at<clock_timestamp() FROM billing_store_subscription WHERE user_id=$1",
        )
        .bind(user_id)
        .bind(provider_id)
        .fetch_one(database.acquire().await?.as_mut())
        .await?;
        assert!(
            retained,
            "complimentary access must not overwrite a provider projection"
        );
        Ok(())
    }
    .await;
    remove(&database, &account.phone_hash).await?;
    result
}
