import { createEffect, createSignal, For, onSettled, Show, untrack } from 'solid-js';
import { useLocation } from '@solidjs/router';
import { listConversations, sendChatMessage, uploadChatPhoto } from '@market/chat-client.js';
import { fetchCardTraderSyncDecisions, fetchPriceDropAlerts } from '@market/api.js';
import {
  addChatTag,
  beginCardDrag,
  chatDropHintVisible,
  clearChatTags,
  closeChatDock,
  dismissChatDropHint,
  dropOnConversation,
  endCardDrag,
  getChatDock,
  getChatDrafts,
  markChatDrop,
  noteListingDrag,
  openChatList,
  openThread,
  pinChatDock,
  removeChatTag,
  setChatTagQty,
  subscribeChatDock,
  syncPokoPageChip,
} from '@market/chat-dock-store.js';
import { chatPersonName, chatPersonPhoto, chatTime } from '@market/chat-format.js';
import { chatPreviewsLookSame, mergeChatPreviewRows, paintableChatPreviews, readChatPreviews, writeChatPreviews } from '@market/chat-history.js';
import { readListingDrag, tagKey } from '@market/chat-listing.js';
import { game } from '@market/game.js';
import { MESSAGES_UNREAD_EVENT, MESSAGES_UNREAD_REFRESH_MS, unreadMessagesCount } from '@market/messages-unread.js';
import {
  getActiveDeskCard,
  isCardTraderSyncPrompt,
  isPriceDropAlertPrompt,
  isPokoPeer,
  POKO_DISPLAY,
  POKO_FULL_NAME,
  POKO_PEER,
  pokoListBlock,
  subscribeActiveDeskCard,
} from '@market/poko-chat.js';
import { APP } from '@market/punchouts.js';
import { warmSellerFromChat } from '@market/seller-seed.js';
import { acceptTrayDrop, messagesTrayId } from '@market/tray-drag.js';
import { MAX_CHAT_PHOTOS, imageFilesFromClipboard, photoFileToJpeg } from '@market/user-photos.js';
import mascotUrl from '@market/assets/pokoin-mascot@8x.png';
import '@market/chat-dock.css';
import { createChatThread } from '../lib/chat-thread.js';
import { carriesListing } from '../lib/drag.js';
import { fromExternalStore } from '../lib/external.js';
import { createPokoThread } from '../lib/poko-thread.js';
import { accountProfile } from '../stores/account.js';
import { authUser, getBearer, signedIn } from '../stores/auth.js';
import { searchLang } from '../stores/locale.js';
import AppLink from './AppLink.jsx';
import Avatar from './Avatar.jsx';
import ChatListingTag from './ChatListingTag.jsx';
import ChatPhotos from './ChatPhotos.jsx';
import { OnlineAvatar, PresenceLine } from './ChatPresence.jsx';
import ChatRankedList from './ChatRankedList.jsx';
import ChatText from './ChatText.jsx';
import PokoPriceDropAlertCard from './PokoPriceDropAlertCard.jsx';
import PokoSilverLock, { pokoLocked } from './PokoSilverLock.jsx';
import PokoSyncDecisionCard from './PokoSyncDecisionCard.jsx';
import PokoThinking from './PokoThinking.jsx';

/** The dock's open / view / peer / draft tags (market/src/chat-dock-store.js). */
const dockState = fromExternalStore(subscribeChatDock, getChatDock);
/** The card desk on screen (Card.jsx publishes it), offered to Poko as a chip. */
const deskCard = fromExternalStore(subscribeActiveDeskCard, getActiveDeskCard);

function draftLine(row, drafts) {
  const tags = drafts?.[row.peerUid]?.tags || [];
  const name = tags.length ? tags[tags.length - 1].cardName : '';
  if (name) return { text: `Draft: ${name}`, draft: true };
  return { text: row.preview || 'No messages yet', draft: false };
}

function signInHref() {
  return `/auth?from=${encodeURIComponent(window.location.pathname + window.location.search)}`;
}

function ConversationList(props) {
  const [rows, setRows] = createSignal(paintableChatPreviews());
  const [seen, setSeen] = createSignal(paintableChatPreviews().length > 0);
  const [drafts, setDrafts] = createSignal(getChatDrafts());
  const [overUid, setOverUid] = createSignal('');
  const [error, setError] = createSignal('');
  const syncPending = () => Number(props.pokoPendingDecisions?.() || 0);
  const dropPending = () => Number(props.pokoPendingDropAlerts?.() || 0);

  // The rows this list paints: what the store holds, plus the answer that just
  // came back. Comparing on the online bit is what keeps a "last seen" minute
  // moving on its own from re-rendering the whole inbox.
  const paint = (result) => {
    const next = mergeChatPreviewRows(readChatPreviews(), result?.conversations || []);
    writeChatPreviews(next);
    setRows((current) => (chatPreviewsLookSame(current, next) ? current : next));
    setDrafts(getChatDrafts());
    setError('');
  };

  // Once when this member signs in.
  createEffect(
    signedIn,
    (on) => {
      if (!on) return undefined;
      let live = true;
      (async () => {
        try {
          const token = await getBearer();
          const result = await listConversations(token);
          if (!live) return;
          paint(result);
        } catch (err) {
          if (live) setError(err.message || 'Could not load conversations.');
        } finally {
          if (live) setSeen(true);
        }
      })();
      return () => {
        live = false;
      };
    },
  );

  // And again on the answer the dock's own 60-second poll brings back: while this
  // list is on screen its presence dots are 150 seconds wide, so they are repainted
  // from a call the badge was already making — no request of the list's own.
  createEffect(
    () => props.answer?.(),
    (result) => {
      if (result) paint(result);
    },
  );

  // Dropping a card on a conversation drafts it there.
  function dragOver(event, uid) {
    if (!carriesListing(event)) return;
    event.preventDefault();
    event.stopPropagation();
    // A blocked ask shows no highlight: the row still opens, and attaches nothing.
    if (isPokoPeer(uid) && pokoLocked()) return;
    setOverUid(uid);
  }

  function dropOn(event, uid, label) {
    event.preventDefault();
    event.stopPropagation();
    setOverUid('');
    const reference = readListingDrag(event);
    if (!reference) return;
    // A member without Silver opens the assistant, and the card stays where it was.
    if (isPokoPeer(uid) && pokoLocked()) {
      props.onPoko?.();
      return;
    }
    acceptTrayDrop(messagesTrayId(uid));
    dropOnConversation(uid, label, reference);
  }

  return (
    <Show
      when={signedIn()}
      fallback={(
        <div class="chat-dock-empty">
          <span class="chat-dock-empty-orb" aria-hidden="true">
            <img src={mascotUrl} alt="" />
          </span>
          <strong>Collector messages &amp; {POKO_FULL_NAME}</strong>
          <p>Chat with sellers, drag cards into threads, or ask {POKO_FULL_NAME} for instant card help.</p>
          <AppLink class="chat-dock-cta" to={signInHref()}>Sign in to chat</AppLink>
        </div>
      )}
    >
      <div class="chat-dock-list" role="list">
        <Show when={props.onPoko}>
          <div
            role="listitem"
            class={['chat-dock-row poko-row is-poko', { 'is-over': overUid() === 'poko' }]}
            onDragOver={(event) => dragOver(event, 'poko')}
            onDragLeave={() => setOverUid('')}
            onDrop={(event) => dropOn(event, POKO_PEER, POKO_DISPLAY)}
          >
            <button type="button" onClick={() => props.onPoko()}>
              <span class="chat-dock-avatar is-poko poko-avatar" aria-hidden="true">
                <img src={mascotUrl} alt="" />
              </span>
              <span class="chat-dock-row-copy">
                <strong class="chat-dock-row-title">
                  {POKO_DISPLAY} <span class="chat-dock-ai-pill">AI</span>
                  <Show when={pokoLocked()}>
                    <span class="pkm-silver-pill is-xs">Silver</span>
                  </Show>
                  <Show when={syncPending() > 0}>
                    <span class="poko-row-badge">{syncPending() > 9 ? '9+' : syncPending()} sync</span>
                  </Show>
                  <Show when={dropPending() > 0}>
                    <span class="poko-row-badge is-drop">{dropPending() > 9 ? '9+' : dropPending()} {dropPending() === 1 ? 'drop' : 'drops'}</span>
                  </Show>
                </strong>
                <em>Ask about cards — drop one to attach</em>
              </span>
            </button>
          </div>
        </Show>
        <Show when={error()}><p class="chat-dock-error" role="alert">{error()}</p></Show>
        <Show
          when={rows().length}
          fallback={<Show when={seen()}><p class="chat-dock-hint">No people yet — talk to {POKO_FULL_NAME} above, or message a seller.</p></Show>}
        >
          <For each={rows()} keyed={(row) => row.pairKey || row.peerUid}>
            {(row) => (
              <div
                role="listitem"
                class={['chat-dock-row', { 'is-over': overUid() === row().peerUid }]}
                onDragOver={(event) => dragOver(event, row().peerUid)}
                onDragLeave={() => setOverUid('')}
                onDrop={(event) => dropOn(event, row().peerUid, row().peerUsername)}
              >
                <button type="button" onClick={() => props.onOpen(row())}>
                  <OnlineAvatar
                    photoUrl={chatPersonPhoto(row())}
                    seed={row().peerUid}
                    name={chatPersonName(row())}
                    size={36}
                    presence={row().presence}
                  />
                  <span class="chat-dock-row-copy">
                    <strong>{chatPersonName(row())}</strong>
                    <em class={draftLine(row(), drafts()).draft ? 'is-draft' : undefined}>{draftLine(row(), drafts()).text}</em>
                  </span>
                  <time>{chatTime(row().updatedAt)}</time>
                </button>
              </div>
            )}
          </For>
        </Show>
      </div>
    </Show>
  );
}

/**
 * Floating messages dock: the chat
 * button, the conversation list, person threads and the Poko assistant, with
 * card drops onto conversations. A lazy chunk the shell loads once the page
 * is idle — never on the first paint.
 */
export default function ChatDock() {
  const location = useLocation();
  const dock = dockState;
  const [text, setText] = createSignal('');
  const [photos, setPhotos] = createSignal([]);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal('');
  const [over, setOver] = createSignal(false);
  const [showDropHint, setShowDropHint] = createSignal(chatDropHintVisible());
  const [unread, setUnread] = createSignal(0);
  // The conversation list from the unread poll the dock already runs. The list of
  // conversations is drawn from the same answer, and its green dots are only good
  // for 150 seconds, so an open list is handed the answer as it comes back.
  const [listAnswer, setListAnswer] = createSignal(null);
  // CardTrader listings waiting on the seller's sync decision, inside Poko.
  const [pokoPendingDecisions, setPokoPendingDecisions] = createSignal(0);
  const [pokoPendingDropAlerts, setPokoPendingDropAlerts] = createSignal(0);
  // This Poko conversation's page-chip state: × turned it off, or these card ids were sent.
  const [chipOff, setChipOff] = createSignal(false);
  const [chipUsed, setChipUsed] = createSignal([]);
  const [renderBody, setRenderBody] = createSignal(dock().open);
  const [panelOpen, setPanelOpen] = createSignal(false);
  let textNow = '';
  let openHoverTimer = null;
  let closeHoverTimer = null;
  let hideBodyTimer = null;
  let suppressHoverUntil = 0;

  const clearHoverTimers = () => {
    if (openHoverTimer) { clearTimeout(openHoverTimer); openHoverTimer = null; }
    if (closeHoverTimer) { clearTimeout(closeHoverTimer); closeHoverTimer = null; }
  };

  function closeNow() {
    clearHoverTimers();
    suppressHoverUntil = Date.now() + 450;
    closeChatDock(textNow);
  }

  function onFabEnter(event) {
    if (event.pointerType !== 'mouse' || dock().open || Date.now() < suppressHoverUntil) return;
    clearHoverTimers();
    openHoverTimer = setTimeout(() => {
      openHoverTimer = null;
      openChatList(undefined, { hover: true });
    }, 90);
  }

  function onFabLeave() {
    if (openHoverTimer) {
      clearTimeout(openHoverTimer);
      openHoverTimer = null;
    }
  }

  function onDockEnter(event) {
    if (event.pointerType !== 'mouse') return;
    if (closeHoverTimer) {
      clearTimeout(closeHoverTimer);
      closeHoverTimer = null;
    }
  }

  function onDockLeave(event) {
    if (event.pointerType !== 'mouse') return;
    if (!dock().open || !dock().hoverOpened) return;
    clearHoverTimers();
    closeHoverTimer = setTimeout(() => {
      closeHoverTimer = null;
      if (dock().open && dock().hoverOpened) closeChatDock(textNow);
    }, 340);
  }

  // Smooth glide-in on open (including first lazy mount) & keep DOM alive for glide-out.
  createEffect(
    () => dock().open,
    (open) => {
      if (hideBodyTimer) { clearTimeout(hideBodyTimer); hideBodyTimer = null; }
      if (open) {
        setRenderBody(true);
        const raf = requestAnimationFrame(() => setPanelOpen(true));
        return () => cancelAnimationFrame(raf);
      }
      setPanelOpen(false);
      hideBodyTimer = setTimeout(() => {
        hideBodyTimer = null;
        setRenderBody(false);
      }, 260);
      return undefined;
    },
  );
  const poko = () => isPokoPeer(dock().peer);
  const threadOpen = () => dock().open && dock().view === 'thread';
  const thread = createChatThread({
    peerUid: () => dock().peer,
    signedIn,
    getBearer,
    enabled: () => threadOpen() && !poko(),
  });
  const pokoThread = createPokoThread({
    uid: () => authUser()?.uid || '',
    signedIn,
    getBearer,
    enabled: () => threadOpen() && poko(),
    pathname: () => location.pathname,
  });
  const blocked = () => poko() && pokoLocked();

  function updateText(value) {
    textNow = value;
    setText(value);
  }

  createEffect(
    () => {
      const state = dock();
      if (!state.open || state.view !== 'thread' || isPokoPeer(state.peer)) return null;
      const username = state.peerLabel && state.peerLabel !== 'Seller' ? state.peerLabel : '';
      if (!username) return null;
      return {
        username,
        uid: state.peer,
        displayName: thread.person()?.displayName || state.peerName,
        photoUrl: thread.person()?.photoUrl || state.peerPhotoUrl,
      };
    },
    (seed) => {
      if (seed) warmSellerFromChat({ ...seed, game: game().apiGame });
    },
  );

  // The unread badge: polled while the dock is closed (and on every route), pushed
  // by the Messages page. An open dock keeps the same poll while it shows its list
  // of conversations, because that list is where the online dots are drawn; a
  // thread is the exception, and it is silent here because it polls on its own.
  createEffect(
    () => [signedIn(), dock().open, dock().view, location.pathname],
    ([on, open, view]) => {
      if (!on || (open && view === 'thread')) {
        if (!on) {
          setUnread(0);
          setPokoPendingDecisions(0);
          setPokoPendingDropAlerts(0);
        }
        return undefined;
      }
      let live = true;
      const refresh = async () => {
        try {
          const token = await getBearer();
          if (!token || !live) return;
          const result = await listConversations(token);
          if (!live) return;
          setUnread(unreadMessagesCount(result?.conversations || []));
          setListAnswer(result);
        } catch (_) {
          /* badge is best-effort */
        }
      };
      // Pending CardTrader sync decisions ride the same poll; a missing endpoint
      // is not an error the seller should see.
      const refreshSync = async () => {
        try {
          const token = await getBearer();
          if (!token || !live) return;
          const result = await fetchCardTraderSyncDecisions(token, { status: 'pending' });
          if (!live) return;
          const pending = Array.isArray(result?.decisions)
            ? result.decisions.length
            : Number(result?.pendingCount || 0);
          setPokoPendingDecisions(pending);
        } catch (_) {
          /* badge is best-effort */
        }
      };
      const refreshDrops = async () => {
        try {
          const token = await getBearer();
          if (!token || !live) return;
          const result = await fetchPriceDropAlerts(token, { status: 'pending' });
          if (!live) return;
          const pending = Number.isFinite(Number(result?.pendingCount))
            ? Number(result.pendingCount)
            : (Array.isArray(result?.alerts) ? result.alerts.length : 0);
          setPokoPendingDropAlerts(pending);
        } catch (_) {
          /* badge is best-effort */
        }
      };
      refresh();
      refreshSync();
      refreshDrops();
      const timer = setInterval(refresh, MESSAGES_UNREAD_REFRESH_MS);
      const syncTimer = setInterval(refreshSync, MESSAGES_UNREAD_REFRESH_MS);
      const dropTimer = setInterval(refreshDrops, MESSAGES_UNREAD_REFRESH_MS);
      return () => {
        live = false;
        clearInterval(timer);
        clearInterval(syncTimer);
        clearInterval(dropTimer);
      };
    },
  );

  createEffect(
    () => [dock().view, dock().peer],
    ([view]) => {
      if (view === 'thread') updateText(untrack(() => dock().text) || '');
    },
  );

  // A Poko conversation lasts while its thread stays open: reopening it offers the page card again.
  createEffect(
    () => threadOpen() && poko(),
    (on, was) => {
      if (on && !was) {
        setChipOff(false);
        setChipUsed([]);
      }
    },
  );

  // Keep the composer's page-card chip on the card being viewed (Poko only).
  createEffect(
    () => ({ state: dock(), pageCard: deskCard(), off: chipOff(), used: chipUsed() }),
    ({ pageCard, off, used }) => {
      syncPokoPageChip({ pageCard, off, used });
    },
  );

  function removeTag(key) {
    if (dock().tags.some((row) => row.pageCard && tagKey(row) === key)) setChipOff(true);
    removeChatTag(key);
  }

  onSettled(() => {
    const onUnread = (event) => {
      if (typeof event?.detail?.count === 'number') setUnread(event.detail.count);
    };
    const onDragStart = (event) => {
      if (!carriesListing(event) && !document.documentElement.classList.contains('is-card-dragging')) return;
      beginCardDrag();
    };
    const onDragOver = (event) => {
      if (!carriesListing(event)) return;
      if (noteListingDrag(textNow) === 'thread') return;
      event.preventDefault();
    };
    const onDragEnd = () => endCardDrag();
    window.addEventListener(MESSAGES_UNREAD_EVENT, onUnread);
    window.addEventListener('dragstart', onDragStart);
    window.addEventListener('dragover', onDragOver);
    window.addEventListener('dragend', onDragEnd);
    return () => {
      clearHoverTimers();
      if (hideBodyTimer) { clearTimeout(hideBodyTimer); hideBodyTimer = null; }
      window.removeEventListener(MESSAGES_UNREAD_EVENT, onUnread);
      window.removeEventListener('dragstart', onDragStart);
      window.removeEventListener('dragover', onDragOver);
      window.removeEventListener('dragend', onDragEnd);
    };
  });

  const handle = () => (dock().peerLabel && dock().peerLabel !== 'Seller' ? dock().peerLabel : '');
  const personName = () => thread.person()?.displayName || dock().peerName || '';
  const personPhoto = () => thread.person()?.photoUrl || dock().peerPhotoUrl || '';
  const label = () => (poko() ? POKO_DISPLAY : (personName() || handle() || 'Seller'));
  const events = () => (poko() ? pokoThread.events() : thread.events());
  const sending = () => busy() || (poko() && pokoThread.busy());
  const threadError = () => error() || (poko() ? pokoThread.error() : thread.error());
  const peerRef = () => ({ uid: dock().peer, username: poko() ? POKO_PEER : handle() });
  const me = () => ({ uid: authUser()?.uid, username: accountProfile()?.username });
  const badgeCount = () => unread() + pokoPendingDecisions() + pokoPendingDropAlerts();

  async function addPhotoFiles(files) {
    const room = MAX_CHAT_PHOTOS - photos().length;
    const list = [...files].filter(Boolean).slice(0, room);
    if (!list.length || room <= 0) return;
    setBusy(true);
    setError('');
    try {
      const token = await getBearer();
      const next = [];
      for (const file of list) {
        const dataUrl = await photoFileToJpeg(file);
        const saved = await uploadChatPhoto(token, dataUrl, 'chat');
        if (saved?.url) next.push(saved.url);
      }
      setPhotos((current) => [...current, ...next].slice(0, MAX_CHAT_PHOTOS));
    } catch (err) {
      setError(err.message || 'Photo was not added.');
    } finally {
      setBusy(false);
    }
  }

  async function send(event) {
    event?.preventDefault();
    const state = dock();
    const message = text().trim();
    if (sending() || (!message && !state.tags.length && !photos().length)) return;
    setError('');
    try {
      if (poko()) {
        const tags = state.tags.slice();
        const attachedImages = photos().slice();
        const typed = text();
        const sentChips = tags.filter((row) => row.pageCard).map((row) => String(row.cardId));
        if (sentChips.length) setChipUsed((used) => [...used, ...sentChips]);
        updateText('');
        setPhotos([]);
        clearChatTags();
        await pokoThread.send({ message, tags, photos: attachedImages });
        // A refused ask puts the draft back where it was typed, so unlocking finds it waiting.
        if (blocked()) {
          updateText(typed);
          setPhotos(attachedImages);
        }
      } else {
        const token = await getBearer();
        if (!token) throw new Error('Sign in to send a message.');
        setBusy(true);
        await sendChatMessage('', message, token, state.tags, state.peer, photos());
        updateText('');
        setPhotos([]);
        clearChatTags();
        await thread.refresh();
      }
    } catch (err) {
      setError(err.message || 'Message was not sent.');
    } finally {
      setBusy(false);
    }
  }

  return (
    <div class="chat-dock-shell">
      <button
        type="button"
        class={['chat-fab', { 'is-hidden': dock().open }]}
        aria-label={badgeCount() > 0 ? `Open messages, ${badgeCount()} unread` : 'Open messages'}
        aria-expanded={dock().open}
        tabIndex={dock().open ? -1 : 0}
        onPointerEnter={onFabEnter}
        onPointerLeave={onFabLeave}
        onClick={() => {
          clearHoverTimers();
          suppressHoverUntil = 0;
          openChatList();
        }}
      >
        <svg class="chat-fab-ico" viewBox="0 0 24 24" width="24" height="24" aria-hidden="true">
          <path
            fill="currentColor"
            d="M12 3C6.75 3 2.5 6.8 2.5 11.5c0 2.48 1.18 4.72 3.08 6.27-.14 1.12-.58 2.26-1.26 3.1a.45.45 0 0 0 .42.72c1.82-.2 3.44-.83 4.68-1.63.82.19 1.68.29 2.58.29 5.25 0 9.5-3.8 9.5-8.5S17.25 3 12 3Z"
          />
          <circle cx="8.5" cy="11.5" r="1.25" fill="#14121d" />
          <circle cx="12" cy="11.5" r="1.25" fill="#14121d" />
          <circle cx="15.5" cy="11.5" r="1.25" fill="#14121d" />
        </svg>
        <Show when={badgeCount() > 0}>
          <span class="chat-fab-badge" aria-hidden="true">{badgeCount() > 9 ? '9+' : badgeCount()}</span>
        </Show>
      </button>

      <section
        class={['chat-dock', { 'is-open': panelOpen(), 'is-over': over() }]}
        aria-label={dock().view === 'list' ? 'Messages' : `Chat with ${label()}`}
        aria-hidden={!dock().open}
        inert={!dock().open ? '' : undefined}
        onPointerEnter={onDockEnter}
        onPointerLeave={onDockLeave}
        onPointerDown={(event) => {
          if (event.target.closest('[data-chat-close]')) return;
          pinChatDock();
        }}
        onFocusIn={() => pinChatDock()}
        onKeyDown={(event) => {
          if (event.key === 'Escape' && dock().open) {
            event.stopPropagation();
            closeNow();
          }
        }}
        onDragOver={(event) => {
          if (!carriesListing(event)) return;
          event.preventDefault();
          event.stopPropagation();
          pinChatDock();
          if (dock().view === 'thread' && !blocked()) setOver(true);
        }}
        onDragLeave={(event) => {
          if (event.currentTarget.contains(event.relatedTarget)) return;
          setOver(false);
        }}
        onDrop={(event) => {
          if (!carriesListing(event)) return;
          event.preventDefault();
          event.stopPropagation();
          setOver(false);
          pinChatDock();
          if (dock().view !== 'thread' || blocked()) return;
          markChatDrop();
          const reference = readListingDrag(event);
          if (reference) {
            acceptTrayDrop(messagesTrayId(dock().peer || POKO_PEER));
            addChatTag(reference, textNow);
          }
        }}
      >
        <Show when={renderBody()}>
          <header class="chat-dock-head">
            <Show
              when={dock().view === 'thread'}
              fallback={(
                <AppLink class="chat-dock-icon-btn" to={APP.messages} aria-label="Open full messages" title="Open full messages" onClick={() => closeNow()}>
                  <svg viewBox="0 0 20 20" width="15" height="15" aria-hidden="true">
                    <path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" d="M11.5 3.5h5v5M16.5 3.5l-6.5 6.5M8.5 5H5.2A1.7 1.7 0 0 0 3.5 6.7v8.1A1.7 1.7 0 0 0 5.2 16.5h8.1a1.7 1.7 0 0 0 1.7-1.7v-3.3" />
                  </svg>
                </AppLink>
              )}
            >
              <button type="button" class="chat-dock-icon-btn" aria-label="Conversations" onClick={() => openChatList(text())}>
                <svg viewBox="0 0 20 20" width="16" height="16" aria-hidden="true">
                  <path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M12.5 4.5 7 10l5.5 5.5" />
                </svg>
              </button>
            </Show>
            <strong class={['chat-dock-person', { 'is-poko': poko() }]}>
              <Show
                when={poko()}
                fallback={(
                  <Show
                    when={dock().view === 'thread' && handle()}
                    fallback={dock().view === 'thread' ? label() : <span class="chat-dock-title"><span class="chat-dock-live-dot" aria-hidden="true" />Messages</span>}
                  >
                    <AppLink to={`/marketplace/${searchLang()}/users/${encodeURIComponent(handle())}`}>
                      <Avatar src={personPhoto()} seed={dock().peer} name={label()} size={28} />
                      <span class="chat-dock-person-copy">
                        <span>{label()}</span>
                        <PresenceLine presence={thread.presence()} />
                      </span>
                    </AppLink>
                  </Show>
                )}
              >
                <span class="chat-dock-avatar is-poko poko-avatar" aria-hidden="true">
                  <img src={mascotUrl} alt="" />
                </span>
                <span>{POKO_DISPLAY}</span>
                <span class="chat-dock-ai-pill">AI</span>
              </Show>
            </strong>
            <button type="button" class="chat-dock-icon-btn" data-chat-close="1" aria-label="Close chat" onClick={closeNow}>
              <svg viewBox="0 0 20 20" width="15" height="15" aria-hidden="true">
                <path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
              </svg>
            </button>
          </header>
          <Show
            when={dock().view !== 'list'}
            fallback={(
              <ConversationList
                pokoPendingDecisions={pokoPendingDecisions}
                pokoPendingDropAlerts={pokoPendingDropAlerts}
                answer={listAnswer}
                onPoko={() => openThread(POKO_PEER, POKO_DISPLAY, text())}
                onOpen={(row) => openThread(row.peerUid, row.peerUsername, text(), {
                  displayName: row.peerDisplayName,
                  photoUrl: row.peerPhotoUrl,
                })}
              />
            )}
          >
            <div
              class="chat-dock-log"
              ref={(el) => {
                // One log element; whichever thread is active pins and pages it.
                thread.setLog(el);
                pokoThread.setLog(el);
              }}
              onScroll={(event) => (poko() ? pokoThread.onScroll(event) : thread.onScroll(event))}
            >
              <For each={events()} keyed={(event) => event.id}>
                {(event) => (
                  <>
                    <div
                      class={[
                        'chat-bubble',
                        { mine: event().mine, 'is-unavailable': event().source === 'unavailable' || event().source === 'send_failed' },
                      ]}
                    >
                      <Show when={event().text}><ChatText text={event().text} /></Show>
                      <Show when={event().source === 'unavailable'}><p class="chat-dock-hint">Could not reply — try again.</p></Show>
                      <Show when={event().source === 'send_failed'}><p class="chat-dock-hint">Not delivered — try again.</p></Show>
                      <ChatPhotos urls={event().images || []} />
                      <Show when={poko() && isCardTraderSyncPrompt(event())}>
                        <PokoSyncDecisionCard
                          event={event()}
                          getBearer={getBearer}
                          signedIn={signedIn}
                          onUpdated={(count) => {
                            const next = Number(count);
                            if (Number.isFinite(next)) setPokoPendingDecisions(next);
                          }}
                        />
                      </Show>
                      <Show when={poko() && isPriceDropAlertPrompt(event())}>
                        <PokoPriceDropAlertCard
                          event={event()}
                          getBearer={getBearer}
                          signedIn={signedIn}
                          onUpdated={(count) => {
                            const next = Number(count);
                            if (Number.isFinite(next)) setPokoPendingDropAlerts(next);
                          }}
                          onAskPoko={blocked() ? undefined : (row) => {
                            if (row?.cardId) {
                              addChatTag({
                                kind: 'card',
                                cardId: row.cardId,
                                cardName: row.cardName,
                                setName: row.setName,
                                condition: row.condition,
                                language: row.language,
                                imageUrl: row.cardImageUrl,
                                pricePkn: row.newPricePkn,
                                game: row.game || 'pokemon',
                              });
                            }
                            updateText(`Why did ${row?.cardName || 'this card'} drop ${Number(row?.dropPct || 0).toFixed(1)}%? Was it downballed or a real market dip?`);
                          }}
                        />
                      </Show>
                      <Show when={(event().listings || event().cards || []).length}>
                        <span class="chat-tags">
                          <For each={event().listings || event().cards || []}>
                            {(row) => <ChatListingTag row={row} peer={peerRef()} me={me()} defaultGame={poko() ? 'pokemon' : ''} />}
                          </For>
                        </span>
                      </Show>
                      <Show when={!event().text && !(event().listings || event().cards || []).length && !(event().images || []).length && !pokoListBlock(event())}>
                        <p>…</p>
                      </Show>
                    </div>
                    {/* The list is the answer's own card, beside the bubble rather than in it,
                        so there is one frame to read rather than a card inside a bubble. */}
                    <Show when={poko() && pokoListBlock(event())}>
                      <ChatRankedList event={event()} getBearer={getBearer} />
                    </Show>
                  </>
                )}
              </For>
              <Show when={poko() && pokoThread.busy()}>
                <div class="chat-typing-row">
                  <PokoThinking size="sm" />
                </div>
              </Show>
            </div>
            <Show when={threadError()}><p class="chat-dock-error" role="alert">{threadError()}</p></Show>
            <Show
              when={signedIn() && dock().peer && !blocked()}
              fallback={(
                <Show
                  when={blocked()}
                  fallback={(
                    <div class="chat-dock-signin-bar">
                      <span>Sign in to message {poko() ? POKO_FULL_NAME : 'this seller'}.</span>
                      <AppLink class="chat-dock-cta-sm" to={signInHref()}>Sign in</AppLink>
                    </div>
                  )}
                >
                  <PokoSilverLock />
                </Show>
              )}
            >
              <form class="chat-dock-compose" onSubmit={send}>
                <Show
                  when={dock().tags.length}
                  fallback={(
                    <Show when={showDropHint()}>
                      <p class="chat-dock-hint chat-dock-hint-row">
                        <span>Drop a card here to attach it.</span>
                        <button
                          type="button"
                          class="chat-hint-x"
                          aria-label="Hide hint"
                          onClick={() => {
                            dismissChatDropHint();
                            setShowDropHint(false);
                          }}
                        >×</button>
                      </p>
                    </Show>
                  )}
                >
                  <div class="chat-dock-tags">
                    <For each={dock().tags} keyed={(row) => tagKey(row)}>
                      {(row) => (
                        <ChatListingTag
                          row={row()}
                          trayId={messagesTrayId(dock().peer || POKO_PEER)}
                          onRemove={removeTag}
                          onQty={setChatTagQty}
                          peer={peerRef()}
                          me={me()}
                          defaultGame={poko() ? 'pokemon' : ''}
                        />
                      )}
                    </For>
                  </div>
                </Show>
                <Show when={photos().length}>
                  <div class="chat-photo-draft">
                    <ChatPhotos urls={photos()} />
                    <button type="button" onClick={() => setPhotos([])}>Clear photos</button>
                  </div>
                </Show>
                <div class="chat-dock-field">
                  <label class="chat-photo-add" aria-label="Add photos" title="Add photos">
                    <svg viewBox="0 0 20 20" width="16" height="16" aria-hidden="true">
                      <path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" d="M10 4.5v11M4.5 10h11" />
                    </svg>
                    <input
                      type="file"
                      accept="image/*"
                      multiple
                      hidden
                      onChange={(event) => {
                        const files = [...(event.target.files || [])];
                        event.target.value = '';
                        addPhotoFiles(files);
                      }}
                      disabled={busy() || photos().length >= MAX_CHAT_PHOTOS}
                    />
                  </label>
                  <label class="sr-only" for="chat-dock-input">Message</label>
                  <textarea
                    id="chat-dock-input"
                    rows="1"
                    maxlength={1000}
                    value={text()}
                    placeholder={poko() ? `Ask ${POKO_FULL_NAME} anything…` : (handle() ? `Message @${handle()}…` : 'Write a message…')}
                    onInput={(event) => {
                      pinChatDock();
                      updateText(event.target.value);
                    }}
                    onPaste={(event) => {
                      const files = imageFilesFromClipboard(event.clipboardData);
                      if (!files.length) return;
                      event.preventDefault();
                      addPhotoFiles(files);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === 'Enter' && !event.shiftKey) {
                        event.preventDefault();
                        send(event);
                      }
                    }}
                  />
                  <button type="submit" class="chat-send-btn" disabled={sending() || (!text().trim() && !dock().tags.length && !photos().length)} aria-label="Send">
                    <svg viewBox="0 0 20 20" width="15" height="15" aria-hidden="true">
                      <path fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" d="M10 15.5v-11M5.5 9 10 4.5 14.5 9" />
                    </svg>
                  </button>
                </div>
              </form>
            </Show>
          </Show>
        </Show>
      </section>
    </div>
  );
}
