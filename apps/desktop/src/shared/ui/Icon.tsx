export function Icon({ name, className }: { name: string; className?: string }) {
  const paths: Record<string, string> = {
    search:
      'M11 4a7 7 0 1 0 4.9 12l4.55 4.55 1.4-1.4-4.55-4.55A7 7 0 0 0 11 4Zm0 2a5 5 0 1 1 0 10 5 5 0 0 1 0-10Z',
    stop: 'M7 7h10v10H7Z',
    pause: 'M7 5h3.5v14H7V5Zm6.5 0H17v14h-3.5V5Z',
    play: 'M8 5.5v13l10.5-6.5Z',
    undo: 'M9 7H5.8l2.6-2.6L7 3 2 8l5 5 1.4-1.4L5.8 9H9a6 6 0 1 1-5.6 8h2.1A4 4 0 1 0 9 7Z',
    redo: 'M15 7h3.2l-2.6-2.6L17 3l5 5-5 5-1.4-1.4 2.6-2.6H15a6 6 0 1 0 5.6 8h-2.1A4 4 0 1 1 15 7Z',
    plus: 'M11 5h2v6h6v2h-6v6h-2v-6H5v-2h6Z',
    chevron: 'm9 18 6-6-6-6',
    check: 'm9.5 16.2-4.2-4.2-1.4 1.4 5.6 5.6 11-11-1.4-1.4-9.6 9.6Z',
    close:
      'M6.4 5 12 10.6 17.6 5 19 6.4 13.4 12l5.6 5.6-1.4 1.4-5.6-5.6L6.4 19 5 17.6l5.6-5.6L5 6.4 6.4 5Z',
    command:
      'M9 6a3 3 0 1 0-3 3h3V6Zm2 0v3h2V6h-2Zm4 0v3h3a3 3 0 1 0-3-3ZM9 11H6a3 3 0 1 0 3 3v-3Zm2 0v2h2v-2h-2Zm4 0v3a3 3 0 1 0 3-3h-3Zm-6 5H6a1 1 0 1 1 1-1h2v1Zm2-1h2v2h-2v-2Zm4 0h2a1 1 0 1 1-2 1v-1Z',
    pointer: 'm6 3 12 9-5.2 1.1 3.5 6.1-2.1 1.2-3.5-6.1L7 18.6 6 3Z',
    pencil:
      'm4 16.8-.8 3.8 3.8-.8L18.7 8.1l-3-3L4 16.8Zm12.4-13.1 3 3 1.1-1.1a1.4 1.4 0 0 0 0-2l-1-1a1.4 1.4 0 0 0-2 0l-1.1 1.1Z',
    showcase: 'M3 4h18v13H3V4Zm2 2v9h14V6H5Zm5 1.5v6l5-3-5-3ZM8 19h8v2H8v-2Z',
    mobile:
      'M7 2h10a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2Zm0 2v14h10V4H7Zm4 15h2v1h-2v-1Z',
    cleanDisplay:
      'M4 4h6v2H7.4l3.3 3.3-1.4 1.4L6 7.4V10H4V4Zm10 0h6v6h-2V7.4l-3.3 3.3-1.4-1.4L16.6 6H14V4ZM4 14h2v2.6l3.3-3.3 1.4 1.4L7.4 18H10v2H4v-6Zm14 0h2v6h-6v-2h2.6l-3.3-3.3 1.4-1.4 3.3 3.3V14Z',
    // An artist's palette with its paint wells cut out.
    theme:
      'M12 3a9 9 0 0 0 0 18 1.5 1.5 0 0 0 1.1-2.5 1.5 1.5 0 0 1 1.1-2.5H16a5 5 0 0 0 5-5c0-4.4-4-8-9-8ZM6.5 13.5a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3Zm3-4a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3Zm5 0a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3Zm3 4a1.5 1.5 0 1 1 0-3 1.5 1.5 0 0 1 0 3Z',
    exportVideo: 'M11 15V6.8L8.4 9.4 7 8l5-5 5 5-1.4 1.4L13 6.8V15h-2Zm-6 2h14v2H5v-2Z',
    scissors:
      'M8 5a3 3 0 1 0 0 6 3 3 0 0 0 0-6Zm0 2a1 1 0 1 1 0 2 1 1 0 0 1 0-2Zm0 6a3 3 0 1 0 0 6 3 3 0 0 0 0-6Zm0 2a1 1 0 1 1 0 2 1 1 0 0 1 0-2Zm2-4 10-6v2l-8 5 8 5v2l-10-6v-2Z',
    zoomOut: 'M5 11h14v2H5v-2Z',
    zoomIn: 'M11 5h2v6h6v2h-6v6h-2v-6H5v-2h6V5Z',
    collapse: 'm5 9 7 7 7-7-1.4-1.4L12 13.2 6.4 7.6 5 9Z',
    expand: 'm5 15 1.4 1.4L12 11.8l5.6 4.6L19 15l-7-7-7 7Z',
    maximize: 'M4 4h6v2H6v4H4V4Zm10 0h6v6h-2V6h-4V4ZM4 14h2v4h4v2H4v-6Zm14 0h2v6h-6v-2h4v-4Z',
    restore: 'M7 7h10v10H7V7Zm2 2v6h6V9H9Z',
    curve:
      'M2.7 15.6C5.7 7.2 9.4 6.3 12.4 10.2C15 13.6 17.5 13.7 21.3 6.4L22.9 7.2C18.7 15.7 15 16.5 11.9 12.5C9.3 9.2 7 9.6 4.3 17.1Z',
    // Notes of different lengths lined up against a grid line.
    quantize: 'M3 3h2v18H3V3Zm4 3h10v3H7V6Zm0 5h6v3H7v-3Zm0 5h13v3H7v-3Z',
    // A solid note in front of an outlined note from another track.
    ghostNotes: 'M9 5h12v6H9V5Zm2 2v2h8V7h-8ZM3 13h12v6H3v-6Z',
    copy: 'M8 8h12v12H8V8ZM4 4h10v2H6v8H4V4Z',
    speaker: 'M4 9h4l5-4v14l-5-4H4V9Zm11.6-.5a6.3 6.3 0 0 1 0 7l-1.6-1.2a4.3 4.3 0 0 0 0-4.6Z',
    speakerOff:
      'M4 9h4l5-4v14l-5-4H4V9Zm11.3.7 1.4-1.4 2.3 2.3 2.3-2.3 1.4 1.4-2.3 2.3 2.3 2.3-1.4 1.4-2.3-2.3-2.3 2.3-1.4-1.4 2.3-2.3-2.3-2.3Z',
    loop: 'M7 7h10v3l4-4-4-4v3H5v6h2V7Zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4Z',
    module: 'M4 4h7v7H4V4Zm9 0h7v7h-7V4ZM4 13h7v7H4v-7Zm9 0h7v7h-7v-7Z',
    wave: 'M3 10h2v4H3v-4Zm4-3h2v10H7V7Zm4-4h2v18h-2V3Zm4 4h2v10h-2V7Zm4 3h2v4h-2v-4Z',
    note: 'M12 3v10.55A4 4 0 1 0 14 17V7h4V3h-6Z',
    keys: 'M4 17h16v2H4v-2Zm0-11h3v9H4V6Zm6.5 0h3v9h-3V6Zm6.5 0h3v9h-3V6Z',
    computerKeyboard:
      'M2 6h20v12H2V6Zm2 2v8h16V8H4Zm1 1h2v2H5V9Zm3 0h2v2H8V9Zm3 0h2v2h-2V9Zm3 0h2v2h-2V9Zm3 0h2v2h-2V9ZM7 13h10v2H7v-2Z',
    mixer:
      'M5 4h2v5h2v2H7v9H5v-9H3V9h2V4Zm6 0h2v9h2v2h-2v5h-2v-5H9v-2h2V4Zm6 0h2v3h2v2h-2v11h-2V9h-2V7h2V4Z',
    grip: 'M9 5h2v2H9V5Zm4 0h2v2h-2V5ZM9 11h2v2H9v-2Zm4 0h2v2h-2v-2ZM9 17h2v2H9v-2Zm4 0h2v2h-2v-2Z',
    more: 'M6 10a2 2 0 1 1 0 4 2 2 0 0 1 0-4Zm6 0a2 2 0 1 1 0 4 2 2 0 0 1 0-4Zm6 0a2 2 0 1 1 0 4 2 2 0 0 1 0-4Z',
    import: 'M12 3 6.6 8.4 8 9.8l3-3V15h2V6.8l3 3 1.4-1.4L12 3ZM5 18h14v2H5v-2Z',
    export: 'M12 15 6.6 9.6 8 8.2l3 3V3h2v8.2l3-3 1.4 1.4L12 15ZM5 18h14v2H5v-2Z',
    trash: 'M9 3h6l1 2h4v2H4V5h4l1-2ZM6 9h12l-1 12H7L6 9Zm4 2v8h1.5v-8H10Zm2.5 0v8H14v-8h-1.5Z',
    folder: 'M3 5h7l2 2h9v12H3V5Zm2 4v8h14V9H5Z',
    inspector: 'M3 4h18v16H3V4Zm2 2v12h9V6H5Zm11 0v12h3V6h-3Z',
    route:
      'M5 4a3 3 0 0 1 1 5.83V11h7a3 3 0 0 0 3-3V6h-2l3-3 3 3h-2v2a5 5 0 0 1-5 5H6v1.17A3 3 0 1 1 4 14.17V9.83A3 3 0 0 1 5 4Z',
    history:
      'M13 3a9 9 0 0 0-9 9H1l3.89 3.89.07.14L9 12H6c0-3.87 3.13-7 7-7s7 3.13 7 7-3.13 7-7 7c-1.93 0-3.68-.79-4.94-2.06l-1.42 1.42A8.95 8.95 0 0 0 13 21a9 9 0 0 0 0-18Zm-1 5v5l4.28 2.54.72-1.21-3.5-2.08V8H12Z',
  };
  return (
    <svg aria-hidden="true" viewBox="0 0 24 24" className={className}>
      <path d={paths[name] ?? paths.plus} />
    </svg>
  );
}
