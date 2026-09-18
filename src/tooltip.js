// Подсказки вместо системных `title` — как Tooltip в shadcn/ui: тёмная
// плашка на светлой теме и светлая на тёмной, появляется с задержкой, а
// пока водишь по соседним кнопкам — сразу, без повторного ожидания.
//
// Разметку трогать не нужно: любой элемент с `title` получает такую
// подсказку. При наведении `title` переезжает в `data-tip`, чтобы Windows
// не показывала поверх свою. Код, который потом снова пишет `el.title`,
// просто обновляет текст — при следующем наведении он переедет тоже.
(() => {
  const OPEN_DELAY = 500;
  // Сколько после закрытия соседняя подсказка открывается без задержки.
  const WARM_WINDOW = 400;
  // Отступ с учётом стрелки.
  const GAP = 10;
  const EDGE = 8;

  const tip = document.createElement('div');
  tip.className = 'tooltip';
  tip.setAttribute('role', 'tooltip');
  tip.id = 'klutzTooltip';
  document.body.appendChild(tip);

  let target = null;
  let timer = 0;
  let closedAt = 0;

  function textOf(el) {
    const t = el.getAttribute('title');
    if (t !== null) {
      el.removeAttribute('title');
      if (t.trim()) el.dataset.tip = t;
      else delete el.dataset.tip;
    }
    return el.dataset.tip || '';
  }

  function place() {
    const r = target.getBoundingClientRect();
    const w = tip.offsetWidth;
    const h = tip.offsetHeight;
    // Сверху, как у shadcn; не влезает — снизу.
    let side = 'top';
    let top = r.top - h - GAP;
    if (top < EDGE) {
      side = 'bottom';
      top = r.bottom + GAP;
    }
    const left = Math.min(Math.max(r.left + r.width / 2 - w / 2, EDGE), window.innerWidth - w - EDGE);
    tip.style.left = `${Math.round(left)}px`;
    tip.style.top = `${Math.round(top)}px`;
    tip.dataset.side = side;
    // Стрелка смотрит в центр элемента, даже когда плашку прижало к краю окна.
    const arrow = Math.min(Math.max(r.left + r.width / 2 - left, 12), w - 12);
    tip.style.setProperty('--arrow-x', `${Math.round(arrow)}px`);
  }

  function show() {
    if (!target || !target.isConnected) return;
    const text = textOf(target);
    if (!text) return;
    tip.textContent = text;
    tip.classList.remove('open');
    tip.style.display = 'block';
    place();
    // Перезапуск анимации: без кадра между display и классом её не видно.
    void tip.offsetWidth;
    tip.classList.add('open');
    target.setAttribute('aria-describedby', tip.id);
  }

  function hide() {
    clearTimeout(timer);
    if (target) target.removeAttribute('aria-describedby');
    if (tip.classList.contains('open')) closedAt = Date.now();
    tip.classList.remove('open');
    tip.style.display = 'none';
    target = null;
  }

  function arm(el) {
    if (el === target) return;
    const warm = tip.classList.contains('open') || Date.now() - closedAt < WARM_WINDOW;
    hide();
    target = el;
    textOf(el);
    if (!el.dataset.tip) {
      target = null;
      return;
    }
    if (warm) show();
    else timer = setTimeout(show, OPEN_DELAY);
  }

  const owner = (node) => (node instanceof Element ? node.closest('[title], [data-tip]') : null);

  document.addEventListener('pointerover', (e) => {
    const el = owner(e.target);
    if (el) arm(el);
    else if (target) hide();
  });
  document.addEventListener('pointerout', (e) => {
    if (target && !target.contains(e.relatedTarget)) hide();
  });
  // С клавиатуры — только при видимом фокусе, как у shadcn.
  document.addEventListener('focusin', (e) => {
    const el = owner(e.target);
    if (el && e.target.matches(':focus-visible')) arm(el);
  });
  document.addEventListener('focusout', () => {
    if (target) hide();
  });
  document.addEventListener('pointerdown', hide, true);
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') hide();
  });
  window.addEventListener('scroll', hide, true);
  window.addEventListener('blur', hide);
})();
