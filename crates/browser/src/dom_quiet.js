            new Promise(resolve => {
      let quietTimer;
      let deadlineTimer;
      let completed = false;
      const observers = [];
      const observedRoots = new Set();
      const done = value => {
        if (completed) return;
        completed = true;
        clearTimeout(quietTimer);
        clearTimeout(deadlineTimer);
        for (const observer of observers) observer.disconnect();
        resolve(value);
      };
      const changed = () => {
        discoverRoots();
        clearTimeout(quietTimer);
        quietTimer = setTimeout(() => done(true), __QUIET__);
      };
      const discoverRoots = () => {
        const pending = [document];
        let discovered = false;
        let scanned = 0;
        while (pending.length && scanned < __SCANNED__) {
          const root = pending.shift();
          if (!root) continue;
          if (!observedRoots.has(root)) {
            const observer = new MutationObserver(changed);
            observer.observe(root, { subtree: true, childList: true, attributes: true, characterData: true });
            observedRoots.add(root);
            observers.push(observer);
            discovered = true;
          }
          const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
          let node;
          while ((node = walker.nextNode()) && scanned < __SCANNED__) {
            scanned++;
            if (node.shadowRoot) pending.push(node.shadowRoot);
            if (node.localName === 'iframe' || node.localName === 'frame') {
              try { if (node.contentDocument) pending.push(node.contentDocument); } catch {}
            }
          }
        }
        if (discovered) {
          clearTimeout(quietTimer);
          quietTimer = setTimeout(() => done(true), __QUIET__);
        }
      };
      discoverRoots();
      deadlineTimer = setTimeout(() => done(false), __DEADLINE__);
    })
