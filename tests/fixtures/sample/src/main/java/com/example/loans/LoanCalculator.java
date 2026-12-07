package com.example.loans;

import java.math.BigDecimal;
import java.math.MathContext;

/** French amortization: every monthly payment is the same. */
public class LoanCalculator {
    private static final MathContext MC = MathContext.DECIMAL64;

    public Money monthlyPayment(Loan loan) {
        if (loan.getMonths() > LoanLimits.MAX_MONTHS) {
            throw new IllegalArgumentException("a loan lasts at most " + LoanLimits.MAX_MONTHS + " months");
        }
        BigDecimal principal = loan.getPrincipal().getAmount();
        BigDecimal months = BigDecimal.valueOf(loan.getMonths());
        BigDecimal rate = monthlyRate(loan.getAnnualRatePercent());
        if (rate.signum() == 0) {
            return Money.of(principal.divide(months, MC));
        }
        BigDecimal discount = BigDecimal.ONE.subtract(BigDecimal.ONE.add(rate).pow(-loan.getMonths(), MC));
        return Money.of(principal.multiply(rate).divide(discount, MC));
    }

    public Money totalInterest(Loan loan) {
        return monthlyPayment(loan).times(loan.getMonths()).minus(loan.getPrincipal());
    }

    /** Package-private on purpose: the tests use it from the same package. */
    static BigDecimal monthlyRate(BigDecimal annualRatePercent) {
        return Rates.monthly(annualRatePercent);
    }

    /** A nested class: for jloop it is part of LoanCalculator. */
    private static final class Rates {
        private static final BigDecimal HUNDRED = BigDecimal.valueOf(100);
        private static final BigDecimal MONTHS_PER_YEAR = BigDecimal.valueOf(12);

        static BigDecimal monthly(BigDecimal annualRatePercent) {
            return annualRatePercent.divide(HUNDRED, MC).divide(MONTHS_PER_YEAR, MC);
        }
    }
}
