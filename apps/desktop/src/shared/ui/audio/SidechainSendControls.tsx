import type { ComponentProps } from 'react';
import { SendRow } from './SendRow';

type SidechainSendControlsProps = Omit<
  ComponentProps<typeof SendRow>,
  'label' | 'endpoint' | 'removeLabel'
> & {
  /** The other end of the sidechain: the target device from a Track, the source Track from a device. */
  endpointName: string;
};

export function SidechainSendControls({ endpointName, ...row }: SidechainSendControlsProps) {
  return (
    <SendRow
      {...row}
      label={`${endpointName} sidechain`}
      endpoint={<span title={endpointName}>{endpointName}</span>}
      removeLabel="Remove Sidechain"
    />
  );
}
