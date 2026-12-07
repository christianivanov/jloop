package com.example.loans;

import java.math.BigDecimal;

/** An opening fee, looked up by name at runtime (see FeesPluginTest). */
public class Fees {
    public BigDecimal openingFeePercent() {
        return new BigDecimal("1.00");
    }
}
