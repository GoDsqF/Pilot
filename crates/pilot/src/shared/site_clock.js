(offset) => {
    if (["chrome:", "chrome-untrusted:", "chrome-extension:", "devtools:"].includes(location.protocol)) {
        return;
    }

    const { apply, construct } = Reflect;
    const { defineProperty, getOwnPropertyDescriptor, getOwnPropertyNames } = Object;
    const wrapMethod = (object, key, handler) => {
        const descriptor = getOwnPropertyDescriptor(object, key);
        descriptor.value = new Proxy(descriptor.value, { apply: handler });
        defineProperty(object, key, descriptor);
    };
    const offsetGetter = (object, key, shift) => {
        const descriptor = getOwnPropertyDescriptor(object, key);
        if (descriptor?.get) {
            descriptor.get = new Proxy(descriptor.get, {
                apply: (getter, receiver) => shift(apply(getter, receiver, [])),
            });
            defineProperty(object, key, descriptor);
        }
    };

    const NativeDate = Date;
    const now = NativeDate.now;
    const toString = NativeDate.prototype.toString;
    const shiftedNow = () => now() + offset;
    const ShiftedDate = new Proxy(NativeDate, {
        apply: () => apply(toString, new NativeDate(shiftedNow()), []),
        construct: (target, args, newTarget) => construct(
            target, args.length === 0 ? [shiftedNow()] : args, newTarget
        ),
    });
    wrapMethod(NativeDate, "now", shiftedNow);
    defineProperty(NativeDate.prototype, "constructor", { value: ShiftedDate });
    defineProperty(globalThis, "Date", { value: ShiftedDate });

    // Keep monotonic durations unchanged; only shift epoch-based navigation timestamps.
    offsetGetter(Performance.prototype, "timeOrigin", (value) => value + offset);
    wrapMethod(Performance.prototype, "toJSON", (original, receiver) => {
        const timing = apply(original, receiver, []);
        timing.timeOrigin += offset;
        return timing;
    });
    if (typeof PerformanceTiming !== "undefined") {
        const shiftRecorded = (value) => value === 0 ? 0 : value + offset;
        for (const key of getOwnPropertyNames(PerformanceTiming.prototype)) {
            offsetGetter(PerformanceTiming.prototype, key, shiftRecorded);
        }
        wrapMethod(PerformanceTiming.prototype, "toJSON", (original, receiver) => {
            const timing = apply(original, receiver, []);
            for (const key of getOwnPropertyNames(timing)) {
                timing[key] = shiftRecorded(timing[key]);
            }
            return timing;
        });
    }

    if (typeof Temporal !== "undefined") {
        const clock = Temporal.Now;
        const { instant, timeZoneId } = clock;
        const { add, toZonedDateTimeISO } = Temporal.Instant.prototype;
        const milliseconds = { milliseconds: offset };
        const shiftedInstant = () => apply(add, instant(), [milliseconds]);
        const zonedNow = (_method, _receiver, [zone = timeZoneId()]) =>
            apply(toZonedDateTimeISO, shiftedInstant(), [zone]);
        wrapMethod(clock, "instant", shiftedInstant);
        wrapMethod(clock, "zonedDateTimeISO", zonedNow);
        const { toPlainDateTime, toPlainDate, toPlainTime } = Temporal.ZonedDateTime.prototype;
        for (const [key, convert] of [
            ["plainDateTimeISO", toPlainDateTime],
            ["plainDateISO", toPlainDate],
            ["plainTimeISO", toPlainTime],
        ]) {
            wrapMethod(clock, key, (...args) => apply(convert, zonedNow(...args), []));
        }
    }
}
