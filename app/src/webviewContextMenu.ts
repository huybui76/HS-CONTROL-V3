// Keep WebKit's page actions off app surfaces while retaining text-edit menus.
document.addEventListener('contextmenu', (event) => {
  const target = event.target;
  const textField = 'textarea, input:is([type=text], [type=search], [type=url], [type=tel], [type=email], [type=password], [type=number], :not([type]))';
  if (target instanceof Element &&
      (target.closest(textField) || (target instanceof HTMLElement && target.isContentEditable))) {
    return;
  }
  event.preventDefault();
});
