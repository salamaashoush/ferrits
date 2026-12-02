export class Widget {
    constructor() {
        this.label = "";
        this.value = 0;
    }
    init(data) {
        if (data) {
            this.label = data.label;
            this.value = data.value;
        }
    }
}

export class MiniPool {
    constructor() {
        this._map = new Map();
        this._seen = new Set();
        this._items = [];
    }
    get(Ctor, data) {
        let bucket = this._map.get(Ctor);
        if (!bucket) {
            bucket = new Array();
            this._map.set(Ctor, bucket);
        }
        const item = new Ctor();
        if (item.init && data) {
            item.init(data);
        }
        bucket.push(item);
        this._seen.add(Ctor);
        this._items.push(item);
        return item;
    }
    count() {
        return this._items.length + this._seen.size * 10;
    }
}

export class BaseRunner {
    constructor() {
        this._log = [];
    }
    run(x) {
        const res = this.compute(x);
        this._log.push(this.tag + ":" + res);
        return res;
    }
    history() {
        return this._log;
    }
}

export class DoubleRunner extends BaseRunner {
    compute(x) {
        return x * 2;
    }
    get tag() {
        return "dbl";
    }
}
