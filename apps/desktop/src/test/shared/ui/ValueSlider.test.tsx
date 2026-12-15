// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { ValueSlider, type ValueControl } from '@/shared/ui/ValueSlider';

afterEach(cleanup);

it('starts one keyboard interaction and commits without restarting it on key-up', () => {
  const control: ValueControl = {
    value: 0.5,
    begin: vi.fn(),
    change: vi.fn(),
    commit: vi.fn(async () => undefined),
    cancel: vi.fn(),
  };
  const range = { min: 0, max: 1, step: 0.1, defaultValue: 0.5 };
  const { rerender } = render(<ValueSlider control={control} range={range} ariaLabel="Gain" />);
  const slider = screen.getByLabelText('Gain');

  fireEvent.keyDown(slider, { key: 'ArrowRight' });
  fireEvent.change(slider, { target: { value: '0.6' } });
  control.value = 0.6;
  rerender(<ValueSlider control={control} range={range} ariaLabel="Gain" />);
  fireEvent.keyDown(slider, { key: 'ArrowRight' });
  fireEvent.keyUp(slider, { key: 'ArrowRight' });

  expect(control.begin).toHaveBeenCalledTimes(1);
  expect(control.change).toHaveBeenCalledWith(0.6);
  expect(control.commit).toHaveBeenCalledWith(0.6);
});
