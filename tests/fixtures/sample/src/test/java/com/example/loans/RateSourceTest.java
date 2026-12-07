package com.example.loans;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.math.BigDecimal;
import org.junit.jupiter.api.Test;

/** Knows only the interface: the implementation comes from ServiceLoader. */
class RateSourceTest {

    @Test
    void findsTheCarRate() {
        assertEquals(new BigDecimal("6.00"), RateSource.load().annualRatePercent("car"));
    }
}
