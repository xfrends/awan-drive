/** A yes/no question in a dialog. Resolves true only when the user picks the confirming button. */
const dialog = document.querySelector<HTMLDialogElement>('#confirm')!;
const title = document.querySelector<HTMLElement>('#confirm-title')!;
const text = document.querySelector<HTMLElement>('#confirm-text')!;
const yes = document.querySelector<HTMLButtonElement>('#confirm-yes')!;

export function ask(options: { title: string; text: string; confirm: string; danger?: boolean }): Promise<boolean> {
  title.textContent = options.title;
  text.textContent = options.text;
  yes.textContent = options.confirm;
  yes.classList.toggle('danger', Boolean(options.danger));
  dialog.returnValue = 'no';
  dialog.showModal();
  return new Promise((resolve) => {
    dialog.addEventListener('close', () => resolve(dialog.returnValue === 'yes'), { once: true });
  });
}
