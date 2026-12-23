import type {
  ArrangementMutationResult,
  AutomationInterpolation,
  AutomationPoint,
  AutomationTarget,
} from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface AutomationApi {
  setAutomation(
    target: AutomationTarget,
    interpolation: AutomationInterpolation,
    points: AutomationPoint[],
  ): Promise<ArrangementMutationResult>;
  previewAutomationValue(
    target: AutomationTarget,
    value: number | null,
    previewToken: number,
  ): Promise<void>;
}

export function createAutomationApi(bridge: HostBridge): AutomationApi {
  async function setAutomation(
    target: AutomationTarget,
    interpolation: AutomationInterpolation,
    points: AutomationPoint[],
  ): Promise<ArrangementMutationResult> {
    return bridge.dispatchControl({
      command: 'automation.set',
      params: { target, interpolation, points },
    });
  }

  async function previewAutomationValue(
    target: AutomationTarget,
    value: number | null,
    previewToken: number,
  ): Promise<void> {
    await bridge.dispatchControl({
      command: 'automation.preview',
      params: { target, value, previewToken },
    });
  }

  return {
    setAutomation,
    previewAutomationValue,
  };
}
