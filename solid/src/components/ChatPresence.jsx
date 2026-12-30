import { Show } from 'solid-js';
import { isOnlineNow, presenceLine } from '@market/chat-presence.js';
import Avatar from './Avatar.jsx';

/**
 * How far a person was here, in the two shapes the design has for it: a line
 * under the name inside a conversation, and a dot on the avatar in a list of
 * them. The words come from the reader's own clock and time zone; the online
 * answer comes from the server, so nothing here guesses.
 */

/**
 * The line under the other person's name in a thread header. Its height stays
 * reserved while the thread loads, so the header does not jump when the answer
 * arrives — or when there is none. A Poko thread has no such answer and does not
 * ask for one.
 */
export function PresenceLine(props) {
  const line = () => presenceLine(props.presence);
  return (
    <span class="chat-presence-line">
      <Show when={line()}>
        <Show when={isOnlineNow(props.presence)}>
          <span class="chat-presence-dot" aria-hidden="true" />
        </Show>
        <span class="chat-presence-text">{line()}</span>
      </Show>
    </span>
  );
}

/**
 * A conversation row: the avatar, and on it the dot for a person who is online.
 * The dot is never the only sign — the same word rides along for a screen
 * reader, and a person who is not online gets nothing.
 */
export function OnlineAvatar(props) {
  return (
    <span class="chat-presence-avatar">
      <Avatar
        src={props.photoUrl}
        seed={props.seed}
        name={props.name}
        size={props.size}
      />
      <Show when={isOnlineNow(props.presence)}>
        <span class="chat-presence-badge" aria-hidden="true" />
        <span class="sr-only">online</span>
      </Show>
    </span>
  );
}
