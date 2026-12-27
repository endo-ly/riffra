import type { TrackId } from '@/model/generated';
import { selectTrack, useMirror } from '@/session';
import { Sheet } from '@/shared/ui/Sheet';
import { HistorySheet } from './HistorySheet';
import { MenuSheet } from './MenuSheet';
import { SongsSheet } from './SongsSheet';
import { SoundSheet } from './SoundSheet';
import { TrackSheet } from './TrackSheet';
import { VisualSheet } from './VisualSheet';

export type SheetTarget =
  | { readonly kind: 'songs' }
  | { readonly kind: 'menu' }
  | { readonly kind: 'visual' }
  | { readonly kind: 'history' }
  | { readonly kind: 'track'; readonly trackId: TrackId }
  | { readonly kind: 'sound'; readonly trackId: TrackId };

interface MobileSheetProps {
  target: SheetTarget;
  onOpen: (target: SheetTarget | null) => void;
  onOpenDesktopView?: () => void;
}

/** The one sheet over the screen; going from one to the next only swaps its content. */
export function MobileSheet({ target, onOpen, onOpenDesktopView }: MobileSheetProps) {
  const track = useMirror((mirror) =>
    selectTrack(mirror, 'trackId' in target ? target.trackId : null),
  );
  const close = () => onOpen(null);
  const toMenu = () => onOpen({ kind: 'menu' });

  switch (target.kind) {
    case 'songs':
      return (
        <Sheet title="Songs" onClose={close}>
          <SongsSheet onClose={close} />
        </Sheet>
      );
    case 'menu':
      return (
        <Sheet title="Menu" titleShown={false} onClose={close}>
          <MenuSheet
            onOpenVisual={() => onOpen({ kind: 'visual' })}
            onOpenHistory={() => onOpen({ kind: 'history' })}
            onOpenDesktopView={onOpenDesktopView}
          />
        </Sheet>
      );
    case 'visual':
      return (
        <Sheet title="Visual" dimmed={false} onBack={toMenu} onClose={close}>
          <VisualSheet />
        </Sheet>
      );
    case 'history':
      return (
        <Sheet title="History" onBack={toMenu} onClose={close}>
          <HistorySheet />
        </Sheet>
      );
    case 'track':
      return track ? (
        <Sheet title={track.name} onClose={close}>
          <TrackSheet
            track={track}
            onOpenSound={() => onOpen({ kind: 'sound', trackId: track.id })}
          />
        </Sheet>
      ) : null;
    case 'sound':
      return track ? (
        <Sheet
          title="Sound"
          onBack={() => onOpen({ kind: 'track', trackId: track.id })}
          onClose={close}
        >
          <SoundSheet track={track} />
        </Sheet>
      ) : null;
  }
}
