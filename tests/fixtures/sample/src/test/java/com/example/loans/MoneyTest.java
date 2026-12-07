package com.example.loans;

import static org.junit.jupiter.api.Assertions.assertEquals;

import org.junit.jupiter.api.Test;
import org.junit.jupiter.params.ParameterizedTest;
import org.junit.jupiter.params.provider.CsvSource;

class MoneyTest {

    @Test
    void keepsTwoDecimals() {
        assertEquals("12.50", Money.of("12.5").toString());
    }

    @Test
    void addsAmounts() {
        assertEquals(Money.of("3.30"), Money.of("1.10").plus(Money.of("2.20")));
    }

    @Test
    void equalAmountsAreEqual() {
        assertEquals(Money.of("7"), Money.of("7.00"));
    }

    @ParameterizedTest
    @CsvSource({"2.105, 2.10", "2.115, 2.12", "2.125, 2.12"})
    void roundsHalfEven(String raw, String expected) {
        assertEquals(expected, Money.of(raw).toString());
    }
}
