import { fireEvent, screen, within } from '@testing-library/react';

/** The stage card's operator picker. */
export const stageOperatorPicker = (stage: HTMLElement) =>
  within(stage).getByRole('combobox', { name: /operator/i });

/** Opens a stage's operator picker and clicks the option named `operator`. */
export const pickStageOperator = (stage: HTMLElement, operator: string) => {
  fireEvent.click(stageOperatorPicker(stage));
  fireEvent.click(screen.getByRole('option', { name: new RegExp(`^\\${operator}\\b`) }));
};
