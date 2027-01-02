//! Native Rust port of the Pokoin commerce backend.
//!
//! Owns the shared marketplace commerce surface: listings + inventory, stock
//! CSV, account carts, watchlist/recents/events, seller shop + settings,
//! addresses, shipping/checkout quotes, orders, Stripe Connect/checkout/webhook
//! and the PKN/wPKN/crypto wallet flows.
//!
//! Everything runs on native SQL (Postgres), Redis and direct HTTPS. There is
//! no Node process, no JavaScript engine and no shell-out at request time.
//!
//! The root API binary mounts this crate with:
//!
//! ```ignore
//! let state = pokoin_commerce::DomainState::from_env(pool);
//! let app = pokoin_commerce::router(state);
//! ```

pub mod auth;
/// The CardTrader boundary the integrations crate implements.
pub mod cardtrader;
pub mod cardtrader_adapter;
/// Native Bitcoin P2WPKH payout transactions (BIP143).
pub mod bitcoin;
pub mod config;
pub mod domain;
/// Resend transactional email (`_email.js`).
pub mod email;
pub mod error;
/// Native EVM RLP/EIP-155 transaction encoding and signing (payout paths).
pub mod evm;
/// Native Firestore client (OAuth, documents, queries, transactions) — public
/// reusable infrastructure for every Pokoin Rust service.
pub mod firestore;
/// Marketplace game scoping (Pokémon shared DB + satellite per-game DBs).
pub mod game;
pub mod handlers;
pub mod listing_live;
pub mod listing_origin;
pub mod listing_sync;
/// TCGplayer sync box: job queue, device, price rule, orders. No portal driver.
pub mod channel_sync;
pub mod ports;
/// Read-only daily bulk export of headline prices (the PKP2 camera dictionary).
pub mod price_export;
/// In-memory set of card ids with a Sold-on-Pokoin row (native-sales fast path).
pub mod sales_index;
/// Redis read-through cache for public seller profile fields.
/// Seller API grants, the seller event log and signed outbound webhooks.
pub mod seller_api;
pub mod seller_cache;
pub mod state;
pub mod store;
/// Connecting a command line tool to an account: the code, its rules and its storage.
pub mod tool_sign_in;

pub use auth::{Claims, FirebaseVerifier, TokenVerifier};
pub use firestore::{FirestoreClient, FirestoreWrite, ServiceAccount, StructuredQuery};
pub use config::CommerceConfig;
pub use error::{ApiError, ApiResult};
pub use ports::{ChainClient, Clock, FixedClock, PriceOracle, StripeClient, SystemClock};
pub use state::DomainState;

use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use axum::Router;

/// Every commerce route, ready to merge into the main API router.
///
/// `DomainState` is `Clone` (one `Arc` inside), so the same state can be shared
/// with the search/catalog routers via `Router::with_state`.
pub fn router(state: DomainState) -> Router {
    listing_sync::start(&state);
    seller_api::start(&state);
    handlers::seller_book::start(&state);
    Router::new()
        // listings + inventory + stock CSV
        .route(
            "/api/marketplace-listings",
            get(handlers::listings::marketplace_listings_get)
                .post(handlers::listings::marketplace_listings_post)
                .patch(handlers::listings::marketplace_listings_patch)
                .head(handlers::listings::marketplace_listings_other)
                .fallback(handlers::listings::marketplace_listings_other),
        )
        // BuySell buy orders (non-binding offers; Sell now lists at the offer price)
        .route(
            "/api/marketplace-buy-orders",
            get(handlers::buy_orders::book).post(handlers::buy_orders::create),
        )
        .route(
            "/api/marketplace-buy-orders/board",
            get(handlers::buy_orders::board),
        )
        .route(
            "/api/marketplace-buy-orders/mine",
            get(handlers::buy_orders::mine),
        )
        .route(
            "/api/marketplace-buy-orders/for-my-listings",
            get(handlers::buy_orders::for_my_listings),
        )
        .route(
            "/api/marketplace-buy-orders/{id}",
            axum::routing::patch(handlers::buy_orders::patch).delete(handlers::buy_orders::cancel),
        )
        .route(
            "/api/marketplace-buy-orders/house/sell",
            post(handlers::buy_orders::sell_house),
        )
        .route(
            "/api/marketplace-buy-orders/{id}/sell",
            post(handlers::buy_orders::sell),
        )
        .route(
            "/api/marketplace-listings-csv",
            get(handlers::listings::marketplace_listings_csv_get)
                .post(handlers::listings::marketplace_listings_csv_post),
        )
        // cart + watchlist + recents + events
        .route("/api/marketplace-cart", post(handlers::cart::marketplace_cart))
        .route(
            "/api/marketplace-watchlist",
            post(handlers::cart::marketplace_watchlist),
        )
        .route(
            "/api/marketplace-cart-sync",
            get(handlers::cart::marketplace_cart_sync_get)
                .put(handlers::cart::marketplace_cart_sync_put)
                .options(cart_sync_options)
                .fallback(handlers::cart::cart_sync_method_not_allowed),
        )
        .route(
            "/api/marketplace-recents",
            get(handlers::cart::marketplace_recents_get)
                .put(handlers::cart::marketplace_recents_write)
                .post(handlers::cart::marketplace_recents_write)
                .options(recents_options),
        )
        .route(
            "/api/marketplace-event",
            post(handlers::cart::marketplace_event),
        )
        // site journey steps: keyed but never account-linked. The body cap is the
        // extractor's own limit, so an oversized payload is refused while it is
        // still being read rather than after it has been buffered.
        .route(
            "/api/marketplace-ux-event",
            post(handlers::ux_events::ux_event_post).layer(DefaultBodyLimit::max(
                handlers::ux_events::UX_EVENT_BODY_LIMIT_BYTES,
            )),
        )
        // seller shop + settings
        .route(
            "/api/marketplace-seller-shop",
            get(handlers::seller::marketplace_seller_shop),
        )
        .route(
            "/api/marketplace-seller-settings",
            get(handlers::seller::marketplace_seller_settings_get)
                .post(handlers::seller::marketplace_seller_settings_post),
        )
        // seller API: grants for the signed-in seller, connector for their tools
        .route(
            "/api/seller-api-grants",
            get(handlers::seller_api::seller_api_grants_get)
                .post(handlers::seller_api::seller_api_grants_post),
        )
        .route(
            "/api/cardrails/connector",
            post(handlers::seller_api::cardrails_connector),
        )
        .route("/api/seller-api/v1", post(handlers::seller_api::seller_api_v1))
        // a command line tool asks to be connected, and the person answers in their browser:
        // `docs/TOOL_SIGN_IN.md`. Small bodies, and nothing here may be cached.
        .route(
            "/api/tool-sign-in/start",
            post(handlers::tool_sign_in::start).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/tool-sign-in/poll",
            post(handlers::tool_sign_in::poll).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/tool-sign-in/look",
            post(handlers::tool_sign_in::look).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/tool-sign-in/answer",
            post(handlers::tool_sign_in::answer).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/tool-sign-in/end",
            post(handlers::tool_sign_in::end).layer(DefaultBodyLimit::max(1024)),
        )
        // pricer: a pricing group (or a strategy on chosen listings) applied
        .route("/api/marketplace-pricing-groups/apply", post(handlers::pricer::apply_post))
        .route(
            "/api/marketplace-price-drop-alerts",
            get(handlers::price_drop_alerts::alerts_get)
                .post(handlers::price_drop_alerts::alerts_post),
        )
        // TCGplayer sync box: seller switch, and the device the box calls
        .route(
            "/api/channel-sync",
            get(handlers::channel_sync::channel_sync_get).post(handlers::channel_sync::channel_sync_post),
        )
        .route(
            "/api/channel-orders",
            get(handlers::channel_sync::channel_orders_get),
        )
        .route(
            "/api/channel-sync/device",
            post(handlers::channel_sync::channel_sync_device),
        )
        // addresses + shipping
        .route(
            "/api/account-addresses",
            get(handlers::addresses::account_addresses_get)
                .post(handlers::addresses::account_addresses_post)
                .put(handlers::addresses::account_addresses_put)
                .delete(handlers::addresses::account_addresses_delete)
                .fallback(handlers::addresses::account_addresses_method_not_allowed),
        )
        .route(
            "/api/marketplace-shipping-options",
            get(handlers::addresses::marketplace_shipping_options),
        )
        .route(
            "/api/marketplace-checkout-quote",
            post(handlers::addresses::marketplace_checkout_quote),
        )
        // orders + sales
        .route(
            "/api/marketplace-orders",
            get(handlers::orders::marketplace_orders_get)
                .post(handlers::orders::marketplace_orders_post),
        )
        .route(
            "/api/marketplace-native-sales",
            get(handlers::orders::marketplace_native_sales),
        )
        // Stripe
        .route(
            "/api/stripe-connect-onboard",
            get(handlers::stripe::stripe_connect_onboard_get)
                .post(handlers::stripe::stripe_connect_onboard_post),
        )
        .route(
            "/api/create-order-checkout-session",
            post(handlers::orders::create_order_checkout_session),
        )
        .route(
            "/api/create-pkn-checkout-session",
            post(handlers::stripe::create_pkn_checkout_session),
        )
        .route(
            "/api/stripe-webhook",
            post(handlers::stripe::stripe_webhook).fallback(handlers::stripe::stripe_webhook_method_not_allowed),
        )
        // crypto + wPKN
        .route(
            "/api/crypto-pkn-purchase/{action}",
            get(handlers::crypto::crypto_pkn_purchase).post(handlers::crypto::crypto_pkn_purchase),
        )
        .route(
            "/api/crypto-pkn-sale/{action}",
            get(handlers::crypto::crypto_pkn_sale).post(handlers::crypto::crypto_pkn_sale),
        )
        .route(
            "/api/wpkn-exchange/{action}",
            get(handlers::crypto::wpkn_exchange).post(handlers::crypto::wpkn_exchange),
        )
        .route(
            "/api/wpkn-pkn-quote",
            get(handlers::crypto::wpkn_pkn_quote).post(handlers::crypto::wpkn_pkn_quote),
        )
        // PKN wallet
        .route(
            "/api/marketplace-wallet-activity",
            get(handlers::mobile_activity::wallet_activity),
        )
        .route(
            "/api/top-up-account-balance",
            post(handlers::wallet::top_up_account_balance),
        )
        .route(
            "/api/transfer-account-balance",
            post(handlers::wallet::transfer_account_balance),
        )
        .route(
            "/api/request-pkn-withdraw",
            post(handlers::wallet::request_pkn_withdraw),
        )
        .route("/api/unlock-silver", post(handlers::wallet::unlock_silver))
        .route(
            "/api/extension-download",
            get(handlers::extension::extension_download),
        )
        .route(
            "/api/money-request",
            get(handlers::wallet::money_request_get).post(handlers::wallet::money_request_post),
        )
        .route(
            "/api/earn-pkn",
            post(handlers::wallet::earn_pkn).options(earn_pkn_options),
        )
        // CardTrader Zero picks: the copy that leaves the box leaves the inventory.
        .route("/api/cardtrader-zero-pick", post(handlers::zero_picks::zero_pick))
        .route("/api/cardtrader-zero-picked", get(handlers::zero_picks::zero_picked))
        .with_state(state)
}

async fn cart_sync_options() -> axum::response::Response {
    handlers::cart::options_response("GET, PUT, OPTIONS")
}

async fn recents_options() -> axum::response::Response {
    handlers::cart::options_response("GET, PUT, POST, OPTIONS")
}

async fn earn_pkn_options() -> axum::response::Response {
    handlers::cart::options_response("POST, OPTIONS")
}

/// Convenience alias kept next to the router so the root agent can `use` it.
#[allow(dead_code)]
pub fn commerce_router(state: DomainState) -> Router {
    router(state)
}
