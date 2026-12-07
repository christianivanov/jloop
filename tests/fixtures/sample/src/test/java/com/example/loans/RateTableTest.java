package com.example.loans;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import java.math.BigDecimal;
import org.junit.jupiter.api.Test;

class RateTableTest {

    private final RateTable rates = RateTable.load();

    @Test
    void readsRatesFromTheClasspath() {
        assertEquals(new BigDecimal("3.10"), rates.annualRatePercent("mortgage"));
    }

    @Test
    void rejectsUnknownProducts() {
        assertThrows(IllegalArgumentException.class, () -> rates.annualRatePercent("yacht"));
    }
}
