package com.example.loans;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.IOException;
import java.io.InputStream;
import java.math.BigDecimal;
import java.util.Properties;
import org.junit.jupiter.api.Disabled;
import org.junit.jupiter.api.Nested;
import org.junit.jupiter.api.Test;

class LoanCalculatorTest {

    private final LoanCalculator calculator = new LoanCalculator();

    static Loan loan(String principal, String rate, int months) {
        return Loan.builder()
                .principal(Money.of(principal))
                .annualRatePercent(new BigDecimal(rate))
                .months(months)
                .build();
    }

    @Test
    void monthlyPaymentOfAStandardLoan() {
        assertEquals(Money.of("860.66"), calculator.monthlyPayment(loan("10000", "6", 12)));
    }

    @Test
    void monthlyPaymentWithoutInterest() {
        assertEquals(Money.of("833.33"), calculator.monthlyPayment(loan("10000", "0", 12)));
    }

    @Test
    void monthlyRateIsTheAnnualRateOverTwelve() {
        assertEquals(0, new BigDecimal("0.005").compareTo(LoanCalculator.monthlyRate(new BigDecimal("6"))));
    }

    @Test
    void readsTheSampleLoanFromTestResources() throws IOException {
        Properties sample = new Properties();
        try (InputStream in = getClass().getResourceAsStream("/sample-loan.properties")) {
            sample.load(in);
        }
        Loan loan = loan(sample.getProperty("principal"), sample.getProperty("annualRatePercent"),
                Integer.parseInt(sample.getProperty("months")));
        assertEquals(Money.of("860.66"), calculator.monthlyPayment(loan));
    }

    @Test
    void rejectsLoansLongerThanTheLimit() {
        assertThrows(IllegalArgumentException.class, () -> calculator.monthlyPayment(loan("10000", "6", 600)));
    }

    @Test
    @Disabled("early repayment is not implemented yet")
    void earlyRepaymentReducesInterest() {
    }

    @Nested
    class TotalInterest {

        @Test
        void isWhatYouPayOnTopOfThePrincipal() {
            assertEquals(Money.of("327.92"), calculator.totalInterest(loan("10000", "6", 12)));
        }

        @Test
        void isNeverNegative() {
            assertTrue(calculator.totalInterest(loan("500", "0", 7)).getAmount().signum() >= 0);
        }
    }
}
