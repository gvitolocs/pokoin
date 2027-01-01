/** Minimal crisp icons shared across the deck screens. */

function Icon(props) {
  const size = () => props.size || 16;
  return (
    <svg
      class={props.class}
      viewBox="0 0 24 24"
      width={size()}
      height={size()}
      fill="none"
      stroke="currentColor"
      stroke-width={props.strokeWidth || 1.9}
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      {props.children}
    </svg>
  );
}

export const CardsIcon = (p) => (
  <Icon {...p}>
    <rect x="4" y="4" width="12" height="16" rx="2" />
    <path d="M8 2h10a2 2 0 0 1 2 2v12" />
  </Icon>
);

export const DecksIcon = (p) => (
  <Icon {...p}>
    <path d="M4 7.5 12 3l8 4.5v9L12 21l-8-4.5z" />
    <path d="M12 12 20 7.5M12 12v9M12 12 4 7.5" />
  </Icon>
);

export const PlusIcon = (p) => (
  <Icon {...p}><path d="M12 5v14M5 12h14" /></Icon>
);

export const CheckCircleIcon = (p) => (
  <Icon {...p}><circle cx="12" cy="12" r="9" /><path d="m8.5 12.2 2.4 2.4 4.8-5" /></Icon>
);

export const AlertCircleIcon = (p) => (
  <Icon {...p}><circle cx="12" cy="12" r="9" /><path d="M12 8v4.5M12 16h.01" /></Icon>
);

export const InfoCircleIcon = (p) => (
  <Icon {...p}><circle cx="12" cy="12" r="9" /><path d="M12 11v5M12 8h.01" /></Icon>
);

export const ShareIcon = (p) => (
  <Icon {...p}>
    <circle cx="18" cy="5" r="2.5" />
    <circle cx="6" cy="12" r="2.5" />
    <circle cx="18" cy="19" r="2.5" />
    <path d="m8.2 10.8 7.6-4.4M8.2 13.2l7.6 4.4" />
  </Icon>
);

export const CopyIcon = (p) => (
  <Icon {...p}>
    <rect x="9" y="9" width="12" height="12" rx="2" />
    <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
  </Icon>
);

export const TrashIcon = (p) => (
  <Icon {...p}>
    <path d="M3 6h18M8 6V4h8v2M6 6l1 14a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-14" />
  </Icon>
);

export const UndoIcon = (p) => (
  <Icon {...p}><path d="M4 9h10a5 5 0 0 1 0 10H9" /><path d="M8 5 4 9l4 4" /></Icon>
);

export const RedoIcon = (p) => (
  <Icon {...p}><path d="M20 9H10a5 5 0 0 0 0 10h5" /><path d="m16 5 4 4-4 4" /></Icon>
);

export const MoreIcon = (p) => (
  <Icon {...p}>
    <circle cx="5" cy="12" r="1.4" fill="currentColor" stroke="none" />
    <circle cx="12" cy="12" r="1.4" fill="currentColor" stroke="none" />
    <circle cx="19" cy="12" r="1.4" fill="currentColor" stroke="none" />
  </Icon>
);

export const ImportIcon = (p) => (
  <Icon {...p}><path d="M12 3v12m0 0-4-4m4 4 4-4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" /></Icon>
);

export const ExportIcon = (p) => (
  <Icon {...p}><path d="M12 15V3m0 0-4 4m4-4 4 4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" /></Icon>
);

export const CartIcon = (p) => (
  <Icon {...p}>
    <circle cx="9" cy="20" r="1.5" />
    <circle cx="18" cy="20" r="1.5" />
    <path d="M2.5 4h2.5l2.2 10.2a1.5 1.5 0 0 0 1.5 1.2h9.2a1.5 1.5 0 0 0 1.4-1.1L21 7.5H6" />
  </Icon>
);

export const CloseIcon = (p) => (
  <Icon {...p}><path d="M6 6l12 12M18 6 6 18" /></Icon>
);

export const SearchIcon = (p) => (
  <Icon {...p}><circle cx="10.5" cy="10.5" r="6.5" /><path d="m15.5 15.5 5 5" /></Icon>
);

export const ChartIcon = (p) => (
  <Icon {...p}><path d="M4 20h16M7 16v-5M12 16V7M17 16v-8" /></Icon>
);

export const HandIcon = (p) => (
  <Icon {...p}><path d="M5 12V7a2 2 0 0 1 4 0v4M9 11V5a2 2 0 0 1 4 0v6M13 11V6a2 2 0 0 1 4 0v7a6 6 0 0 1-6 6H9a5 5 0 0 1-5-5v-2z" /></Icon>
);

export const ChevronLeftIcon = (p) => (
  <Icon {...p}><path d="m15 6-6 6 6 6" /></Icon>
);

export const OpenIcon = (p) => (
  <Icon {...p}><path d="M14 4h6v6M20 4l-9 9M10 6H6a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-4" /></Icon>
);
