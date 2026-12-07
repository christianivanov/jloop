package com.example.loans;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.math.BigDecimal;
import org.junit.jupiter.api.Test;

/** Loads Fees by name, like a plugin configured in a file: no compile-time reference. */
class FeesPluginTest {

    @Test
    void theFeesPluginIsAvailable() throws Exception {
        Object fees = Class.forName("com.example.loans.Fees").getDeclaredConstructor().newInstance();
        Object percent = fees.getClass().getMethod("openingFeePercent").invoke(fees);
        assertEquals(new BigDecimal("1.00"), percent);
    }
}
