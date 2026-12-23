/** Index of the choice closest to the value; the first one wins a tie. */
export function nearestChoiceIndex(choices: readonly { value: number }[], value: number): number {
  const distances = choices.map((choice) => Math.abs(choice.value - value));
  return distances.indexOf(Math.min(...distances));
}
