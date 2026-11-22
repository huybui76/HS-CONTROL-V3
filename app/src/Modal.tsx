import { useLayoutEffect, useRef, type ComponentPropsWithoutRef, type KeyboardEvent } from 'react';

export function modalIsOpen(): boolean {
  return document.querySelector('dialog[open]') !== null;
}

type ModalProps = ComponentPropsWithoutRef<'dialog'> & { onDismiss: () => void };

export default function Modal({ children, onDismiss, ...props }: ModalProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const element = dialog.current;
    if (!element) return;
    element.showModal();
    element.querySelector<HTMLElement>('[data-modal-focus]')?.focus();
    return () => element.close();
  }, []);

  function trapTab(event: KeyboardEvent<HTMLDialogElement>) {
    if (event.key !== 'Tab') return;
    const items = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(
      'a[href], button, input, select, textarea, [tabindex]'
    )).filter(element => element.tabIndex >= 0 && !element.matches(':disabled')
      && element.getClientRects().length > 0);
    const index = items.indexOf(document.activeElement as HTMLElement);
    const edge = event.shiftKey ? index <= 0 : index === items.length - 1;
    if (items.length === 0 || edge) {
      event.preventDefault();
      (event.shiftKey ? items.at(-1) : items[0])?.focus();
    }
  }

  return <dialog {...props} ref={dialog} onKeyDown={trapTab} onCancel={event => {
    event.preventDefault();
    onDismiss();
  }}>{children}</dialog>;
}
