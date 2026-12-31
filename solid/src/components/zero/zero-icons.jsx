/** Icons of the picking page: inline strokes in the text colour, always decorative. */
function Icon(props) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={props.size || 20}
      height={props.size || 20}
      fill="none"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      {props.children}
    </svg>
  );
}

export const CheckIcon = (props) => <Icon {...props}><path d="m5.5 12.5 4.3 4.3 8.7-9.3" /></Icon>;
export const CheckAllIcon = (props) => <Icon {...props}><path d="m3 12.5 4 4 7.5-8.5M12 16l.6.6L21 8" /></Icon>;
export const ChevronIcon = (props) => <Icon {...props}><path d="m6.5 9.5 5.5 5.5 5.5-5.5" /></Icon>;
export const FlagIcon = (props) => <Icon {...props}><path d="M6 20.5v-16M6 5h11.5l-2.5 4 2.5 4H6" /></Icon>;
export const PinIcon = (props) => <Icon {...props}><path d="M12 20.5s-6-5.4-6-10.500a6 6 0 0 1 12 0c0 5.1-6 10.5-6 10.500z" /><circle cx="12" cy="10" r="2.2" /></Icon>;
export const UndoIcon = (props) => <Icon {...props}><path d="M8.5 5 4.5 9l4 4" /><path d="M4.5 9H14a5.5 5.5 0 0 1 0 11h-3" /></Icon>;
export const RefreshIcon = (props) => <Icon {...props}><path d="M19 8a7.5 7.5 0 1 0 .8 6" /><path d="M19.5 4v4.200h-4.2" /></Icon>;
export const MoreIcon = (props) => <Icon {...props}><path d="M5.5 12h.01M12 12h.01M18.5 12h.01" stroke-width="3" /></Icon>;
export const SwitchIcon = (props) => <Icon {...props}><path d="M4.5 8.500h13M14 5l3.5 3.500L14 12M19.5 15.500h-13M10 12l-3.5 3.500L10 19" /></Icon>;
export const SortIcon = (props) => <Icon {...props}><path d="M4 7h9M4 12h6M4 17h4" /><path d="M17 19V7M13.5 15.5 17 19l3.5-3.5" /></Icon>;
export const PrintIcon = (props) => <Icon {...props}><path d="M7 9V4.500h10V9M7 17H4.500V9h15v8H17" /><path d="M7 14h10v5.500H7z" /></Icon>;
export const ExportIcon = (props) => <Icon {...props}><path d="M12 15V4.500M8 8.200l4-3.7 4 3.7" /><path d="M5 13.500v6h14v-6" /></Icon>;
export const ListIcon = (props) => <Icon {...props}><rect x="4" y="5" width="4" height="5.5" rx="1" /><rect x="4" y="13.5" width="4" height="5.5" rx="1" /><path d="M11.5 7.800H20M11.5 16.300H20" /></Icon>;
export const GridIcon = (props) => <Icon {...props}><rect x="4.5" y="4.5" width="6" height="6" rx="1.5" /><rect x="13.5" y="4.5" width="6" height="6" rx="1.5" /><rect x="4.5" y="13.5" width="6" height="6" rx="1.5" /><rect x="13.5" y="13.5" width="6" height="6" rx="1.5" /></Icon>;
export const WideIcon = (props) => <Icon {...props}><rect x="4" y="6" width="6.5" height="12" rx="1.2" /><path d="M13.5 8.500H20M13.5 12H20M13.5 15.500h4" /></Icon>;
export const SingleIcon = (props) => <Icon {...props}><rect x="7" y="4" width="10" height="16" rx="1.8" /></Icon>;
export const WarnIcon = (props) => <Icon {...props}><path d="M12 4.5 21 19.5H3z" /><path d="M12 10v4.5M12 17h.01" /></Icon>;
export const InfoIcon = (props) => <Icon {...props}><circle cx="12" cy="12" r="8" /><path d="M12 11.5v4M12 8.300h.01" /></Icon>;
export const LinkIcon = (props) => <Icon {...props}><path d="M10 14a3.500 3.500 0 0 0 5 0l3-3a3.500 3.500 0 0 0-5-5l-1 1" /><path d="M14 10a3.500 3.500 0 0 0-5 0l-3 3a3.500 3.500 0 0 0 5 5l1-1" /></Icon>;
