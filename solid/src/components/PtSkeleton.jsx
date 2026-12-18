import { For } from 'solid-js';

const BAR_HEIGHTS = [
  [54, 34],
  [78, 48],
  [44, 62],
  [90, 52],
  [66, 38],
  [82, 58],
];

/** Stable-height shimmering table placeholder for Power Tools cards. */
export function PtTableSkeleton(props) {
  const rows = () => Array.from({ length: props.rows ?? 6 }, (_, i) => i);
  const cols = () => Array.from({ length: props.cols ?? 6 }, (_, i) => i);
  return (
    <div class="pt-table-wrap pt-table-skel" aria-busy="true" aria-label={props.label || 'Loading rows'}>
      <table class="pt-table" aria-hidden="true">
        <thead>
          <tr>
            <For each={cols()}>
              {(c) => (
                <th>
                  <span class="pt-skel" style={{ width: c === 0 ? '48px' : '72px', height: '10px' }} />
                </th>
              )}
            </For>
          </tr>
        </thead>
        <tbody>
          <For each={rows()}>
            {() => (
              <tr class="pt-skel-tr">
                <For each={cols()}>
                  {(c) => (
                    <td>
                      <span
                        class="pt-skel"
                        style={{
                          width: c === 1 ? '68%' : (c === 0 ? '54px' : '64px'),
                          height: c === 1 ? '14px' : '12px',
                        }}
                      />
                    </td>
                  )}
                </For>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </div>
  );
}

/** Fixed-height (150px) bar chart skeleton matching `.pt-bars` on Purchases & Tax. */
export function PtBarsSkeleton() {
  return (
    <div class="pt-bars" aria-busy="true" aria-label="Loading monthly chart">
      <For each={BAR_HEIGHTS}>
        {([rev, cogs]) => (
          <div class="pt-bar-col" aria-hidden="true">
            <div class="pt-bar-pair">
              <div class="pt-bar-rev pt-skel-bar" style={{ height: `${rev}px` }} />
              <div class="pt-bar-cogs pt-skel-bar" style={{ height: `${cogs}px` }} />
            </div>
            <span class="pt-skel" style={{ width: '36px', height: '10px' }} />
          </div>
        )}
      </For>
    </div>
  );
}
