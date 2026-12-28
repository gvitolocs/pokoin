import { For, Show, untrack } from 'solid-js';
import { useLocation } from '@solidjs/router';
import { sitePage } from '@market/site-pages.js';
import { DeskPanel, PageHead } from '../components/Desk.jsx';

/** One static page (/contact, /privacy, /extension/privacy). */
function SitePage(props) {
  const path = untrack(() => props.path);
  const { page } = sitePage(path);
  document.title = `${page.title} · Pokoin`;

  return (
    <div class="page desk">
      <PageHead kicker={page.eyebrow} title={page.title} lede={page.lead} />
      <For each={page.body}>
        {([heading, copy]) => (
          <DeskPanel title={heading}>
            <p class="page-lede">{copy}</p>
          </DeskPanel>
        )}
      </For>
      <p class="page-lede">
        <a href="/marketplace">Marketplace</a>
        {' · '}
        <a href="/about">About</a>
        {' · '}
        <a href="/privacy">Privacy</a>
      </p>
    </div>
  );
}

/** /contact, /privacy, /extension/privacy. */
export default function Site() {
  const location = useLocation();
  return (
    <Show when={sitePage(location.pathname).path} keyed>
      {(path) => <SitePage path={path} />}
    </Show>
  );
}
