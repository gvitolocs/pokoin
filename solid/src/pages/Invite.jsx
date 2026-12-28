import { createSignal, For, Show } from 'solid-js';
import { formatPknNumber } from '@market/api.js';
import {
  AMBASSADOR_CONTACT,
  AMBASSADOR_MISSIONS_TO_UNLOCK,
  COMPARISON,
  PERKS,
  applyMailto,
} from '@market/ambassador-program.js';
import { brandSrc } from '@market/brand-assets.js';
import {
  COLLECTOR_PROGRESS,
  INVITE_STATUS_LABEL,
  REFERRAL_CLAIM_WINDOW_DAYS,
  REFERRAL_REWARD_PKN,
  inviteLink,
} from '@market/referral.js';
import '@market/referral.css';
import { MissionGrid, TierLadder, TrainerCard } from '../components/AmbassadorProgress.jsx';
import AuthLink from '../components/AuthLink.jsx';
import CopyFeedback from '../components/CopyFeedback.jsx';
import { Alert, DeskPanel } from '../components/Desk.jsx';
import { createReferral } from '../lib/referral.js';
import { signedIn } from '../stores/auth.js';

const STEPS = [
  { title: 'Share your link', text: 'Send pokoin.com/join/you to a friend who collects.' },
  { title: 'They join', text: `They create a Pokoin account within ${REFERRAL_CLAIM_WINDOW_DAYS} days of opening it.` },
  { title: 'First deal', text: 'They complete their first purchase or first sale.' },
  { title: `+${REFERRAL_REWARD_PKN} PKN each`, text: 'Pokoin pays you both, straight into your site balance.' },
];

function shortDate(iso) {
  const parsed = new Date(iso || '');
  return Number.isNaN(parsed.getTime()) ? '' : parsed.toLocaleDateString('en-US', { month: 'short', day: 'numeric' });
}

function ShareLink(props) {
  const [copied, setCopied] = createSignal(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(props.link);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch (_) {
      setCopied(false);
    }
  };
  const share = async () => {
    try {
      await navigator.share({ title: 'Join me on Pokoin', text: `Join Pokoin with my link — we both get ${REFERRAL_REWARD_PKN} PKN.`, url: props.link });
    } catch (_) {
      // Share sheet dismissed.
    }
  };
  return (
    <div class="referral-link">
      <input readOnly value={props.link} aria-label="Your invite link" onFocus={(event) => event.target.select()} />
      <button type="button" class="btn ui-copy-btn" data-done={copied() ? '' : undefined} onClick={copy}>
        <CopyFeedback copied={copied()} label="Copy link" doneLabel="Copied" />
      </button>
      <Show when={typeof navigator !== 'undefined' && navigator.share}>
        <button type="button" class="btn ghost" onClick={share}>Share</button>
      </Show>
    </div>
  );
}

/** /invite: unified Invite & Earn + Ambassador program page. */
export default function Invite() {
  document.title = 'Invite & Ambassadors · Pokoin';
  const { data, error, code } = createReferral(signedIn);
  const link = () => inviteLink(code());
  const stats = () => data()?.stats || { invited: 0, pending: 0, activated: 0, earnedPkn: 0 };
  const progress = () => data()?.ambassador || (signedIn() ? COLLECTOR_PROGRESS : null);

  return (
    <div class="page referral-page amb-page">
      <section class="referral-hero">
        <div class="referral-hero-copy">
          <p class="referral-kicker">Invite &amp; Ambassadors</p>
          <h1>Bring a collector. You both get {REFERRAL_REWARD_PKN} PKN.</h1>
          <p class="referral-lede">
            Share your invite link for {REFERRAL_REWARD_PKN} PKN each after a friend&rsquo;s first purchase or sale —
            or complete {AMBASSADOR_MISSIONS_TO_UNLOCK} community missions to unlock the Pokoin Ambassador badge and perks.
          </p>
          <Show
            when={signedIn()}
            fallback={(
              <div class="referral-cta-row">
                <AuthLink class="btn" to="/auth?from=%2Finvite">Sign in for your invite link</AuthLink>
                <a class="btn ghost" href={applyMailto('')}>Apply to be an Ambassador</a>
              </div>
            )}
          >
            <Show when={error() && !data()}><Alert>{error()}</Alert></Show>
            <Show when={!link() && !data() && !error()}><div class="referral-link is-loading"><div class="skeleton-line" /></div></Show>
            <Show when={link()}><ShareLink link={link()} /></Show>
            <Show when={data() && !link()}>
              <Alert>
                Your invite link is your Pokoin username. <a href="/profile">Pick a username on your profile</a> to get one.
              </Alert>
            </Show>
          </Show>
        </div>
        <Show
          when={signedIn()}
          fallback={<img class="referral-hero-art" src={brandSrc('pokoin-mascot.svg')} alt="" aria-hidden="true" />}
        >
          <dl class="referral-stats">
            <div><dt>Invited</dt><dd>{stats().invited}</dd></div>
            <div><dt>Activated</dt><dd>{stats().activated}</dd></div>
            <div><dt>Earned</dt><dd>{formatPknNumber(stats().earnedPkn)} <small>PKN</small></dd></div>
          </dl>
        </Show>
      </section>

      <Show when={data()?.referredBy}>
        {(by) => (
          <p class="referral-banner">
            You joined with @{by().username}&rsquo;s link.{' '}
            {by().status === 'rewarded'
              ? `You both received ${REFERRAL_REWARD_PKN} PKN.`
              : `Make your first purchase or sale and you both get ${REFERRAL_REWARD_PKN} PKN.`}
          </p>
        )}
      </Show>

      <ol class="referral-steps">
        <For each={STEPS}>
          {(step, index) => (
            <li>
              <span class="referral-step-n">{index() + 1}</span>
              <strong>{step.title}</strong>
              <span>{step.text}</span>
            </li>
          )}
        </For>
      </ol>

      <Show when={signedIn()}>
        <DeskPanel flush title={`Your invites${stats().invited ? ` · ${stats().invited}` : ''}`} class="referral-list-panel">
          <Show
            when={data()?.invited?.length}
            fallback={<p class="page-lede referral-empty">No invites yet. Share your link — invites show up here as soon as someone joins.</p>}
          >
            <ul class="referral-list">
              <For each={data().invited}>
                {(row) => (
                  <li class={`is-${row.status}`}>
                    <span class="referral-list-who">
                      <strong>@{row.username || 'collector'}</strong>
                      <span>
                        Joined {shortDate(row.claimedAt)}
                        {row.rewardedAt ? ` · first ${row.kind === 'sale' ? 'sale' : 'purchase'} ${shortDate(row.rewardedAt)}` : ''}
                      </span>
                    </span>
                    <span class="referral-list-status">{INVITE_STATUS_LABEL[row.status] || row.status}</span>
                    <strong class="referral-list-earned">{row.earnedPkn ? `+${formatPknNumber(row.earnedPkn)} PKN` : '—'}</strong>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </DeskPanel>
      </Show>

      <Show when={progress()}>{(value) => <TrainerCard progress={value()} username={code()} />}</Show>

      <section class="amb-section">
        <h2>Three ways to grow with Pokoin</h2>
        <div class="amb-compare" role="table" aria-label="Referral, Ambassador and Distributor compared">
          <div class="amb-compare-row is-head" role="row">
            <span role="columnheader" />
            <span role="columnheader">Invite &amp; Earn</span>
            <span role="columnheader" class="is-amb">Ambassador</span>
            <span role="columnheader">Distributor</span>
          </div>
          <For each={COMPARISON}>
            {(row) => (
              <div class="amb-compare-row" role="row">
                <span role="rowheader">{row.label}</span>
                <span role="cell">{row.referral}</span>
                <span role="cell" class="is-amb">{row.ambassador}</span>
                <span role="cell">{row.distributor}</span>
              </div>
            )}
          </For>
        </div>
        <p class="referral-fine">
          Invite &amp; Earn is open to everyone: {REFERRAL_REWARD_PKN} PKN for you and your friend after their first purchase or sale.
          Distributors are commercial partners by agreement.
        </p>
      </section>

      <section class="amb-section">
        <h2>Ambassador missions</h2>
        <p class="amb-section-lede">Complete any {AMBASSADOR_MISSIONS_TO_UNLOCK} to become an Ambassador. The Pokoin team verifies each one; referrals count themselves.</p>
        <MissionGrid
          completed={progress() ? progress().completed : null}
          activatedReferrals={progress()?.activatedReferrals || 0}
          referralTarget={progress()?.referralTarget || 3}
        />
      </section>

      <Show when={!progress()}>
        <section class="amb-section">
          <h2>Your path</h2>
          <TierLadder tier="collector" />
        </section>
      </Show>

      <section class="amb-section">
        <h2>Perks</h2>
        <ul class="amb-perks">
          <For each={PERKS}>
            {(perk) => (
              <li>
                <strong>{perk.title}</strong>
                <span>{perk.text}</span>
              </li>
            )}
          </For>
        </ul>
      </section>

      <section class="referral-ambassador-cta">
        <div>
          <strong>Ready to apply or verify a mission?</strong>
          <span>Send your username and details to {AMBASSADOR_CONTACT} and we will update your progress.</span>
        </div>
        <a class="btn" href={applyMailto(code())}>Contact {AMBASSADOR_CONTACT}</a>
      </section>

      <p class="referral-fine">
        Rules: the invited account must be new (created within {REFERRAL_CLAIM_WINDOW_DAYS} days) and must not have bought or sold before.
        Orders between you and the person you invited do not count. Rewards are paid once per invited collector,
        from the Pokoin treasury, and appear in your balance and ledger.
      </p>
    </div>
  );
}
