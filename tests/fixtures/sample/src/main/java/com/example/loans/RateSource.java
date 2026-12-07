package com.example.loans;

import java.math.BigDecimal;
import java.util.ServiceLoader;

/** Where annual rates come from. The implementation is found at runtime with ServiceLoader. */
public interface RateSource {

    BigDecimal annualRatePercent(String product);

    static RateSource load() {
        return ServiceLoader.load(RateSource.class).findFirst()
                .orElseThrow(() -> new IllegalStateException("no RateSource on the classpath"));
    }
}
