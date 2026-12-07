package com.example.loans;

import java.math.BigDecimal;
import lombok.Builder;
import lombok.Value;

/** A fixed-rate loan repaid in equal monthly instalments. */
@Value
@Builder
public class Loan {
    Money principal;
    BigDecimal annualRatePercent;
    int months;
}
