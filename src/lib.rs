use extism_pdk::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const SANDBOX: &str = "https://api-sandbox.asaas.com/v3";
const PRODUCTION: &str = "https://api.asaas.com/v3";

#[derive(Deserialize, Default)]
struct Config {
    environment: Option<String>,
    api_key: Option<String>,
    webhook_token: Option<String>,
}

/// The card typed in the store's checkout. It only exists while the charge is created: it is sent to
/// Asaas and never kept, logged or put in an error message.
#[derive(Deserialize)]
struct Card {
    holder_name: String,
    number: String,
    expiry_month: String,
    expiry_year: String,
    cvv: String,
}

#[derive(Deserialize, Default)]
struct PayerAddress {
    zip: Option<String>,
    number: Option<String>,
    phone: Option<String>,
}

#[derive(Deserialize)]
struct Order {
    order_number: String,
    /// What to charge, installment fee included (the store worked the fee out).
    total_cents: i64,
    /// Card installments chosen; missing from older stores, which means in full.
    #[serde(default)]
    installments: Option<u8>,
    currency: String,
    customer_email: Option<String>,
    customer_name: Option<String>,
    customer_document: Option<String>,
    payment_method: Option<String>,
    today: String,
    card: Option<Card>,
    remote_ip: Option<String>,
    payer_address: Option<PayerAddress>,
    /// The customer agreed to be charged again: give the store the card's token.
    #[serde(default)]
    save_card: bool,
    /// A renewal: the token Asaas gave before.
    #[serde(default)]
    card_token: Option<String>,
}

#[derive(Deserialize)]
struct CreateInput {
    order: Order,
    #[serde(default)]
    config: Config,
}

#[derive(Serialize)]
struct Intent {
    external_id: String,
    status: String,
    payload: Value,
    /// For the store to keep encrypted; never part of `payload`, which the customer sees.
    #[serde(skip_serializing_if = "Option::is_none")]
    card_token: Option<String>,
}

// ---------- pure helpers ----------

/// Sandbox unless the owner chose production on purpose: a wrong word never charges real money.
fn base_url(config: &Config) -> &'static str {
    match config.environment.as_deref().map(str::trim) {
        Some("production") => PRODUCTION,
        _ => SANDBOX,
    }
}

/// Asaas takes 21 installments on Visa and Mastercard at most; the store never sends more.
const MAX_INSTALLMENTS: u8 = 21;

/// How many installments this charge has: more than one only for a card.
fn installment_count(order: &Order) -> u8 {
    if order.payment_method.as_deref() == Some("credit_card") {
        order.installments.unwrap_or(1).max(1)
    } else {
        1
    }
}

/// Puts the amount in the body of a charge. In full: only `value`. In installments: `installmentCount`
/// and `totalValue`, never `installmentValue` as well (Asaas takes one of the two), and Asaas puts the
/// rounding difference in the last installment.
fn set_amount(body: &mut Value, order: &Order) {
    let count = installment_count(order);
    if count > 1 {
        body["installmentCount"] = json!(count);
        body["totalValue"] = reais(order.total_cents);
    } else {
        body["value"] = reais(order.total_cents);
    }
}

fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// The body of a charge paid with the card typed in the store: the card, who holds it and where
/// they live (Asaas asks for both), and the customer's own IP address, never the server's.
fn card_charge(order: &Order, customer: &str, due: &str) -> Result<Value, String> {
    let card = order.card.as_ref().ok_or_else(|| "The card was not sent.".to_string())?;
    let address = order.payer_address.as_ref();
    let zip = address.and_then(|a| a.zip.as_deref()).map(digits).unwrap_or_default();
    let number = address.and_then(|a| a.number.as_deref()).map(str::trim).unwrap_or_default();
    if zip.len() != 8 || number.is_empty() {
        return Err("Asaas needs the zip code and the street number of the payer's address to charge a card.".to_string());
    }
    let ip = order.remote_ip.as_deref().map(str::trim).filter(|ip| !ip.is_empty());
    let Some(ip) = ip else {
        return Err("Asaas needs the customer's IP address to charge a card.".to_string());
    };
    let phone = address.and_then(|a| a.phone.as_deref()).map(digits).unwrap_or_default();
    let mut body = json!({
        "customer": customer,
        "billingType": "CREDIT_CARD",
        "dueDate": due,
        "description": format!("Pedido {}", order.order_number),
        "externalReference": order.order_number,
        "remoteIp": ip,
        "creditCard": {
            "holderName": card.holder_name,
            "number": card.number,
            "expiryMonth": card.expiry_month,
            "expiryYear": card.expiry_year,
            "ccv": card.cvv,
        },
        "creditCardHolderInfo": {
            "name": card.holder_name,
            "email": order.customer_email,
            "cpfCnpj": order.customer_document,
            "postalCode": zip,
            "addressNumber": number,
            "phone": phone,
            "mobilePhone": phone,
        },
    });
    set_amount(&mut body, order);
    Ok(body)
}

/// A renewal charged to the saved card. The token replaces the card and its holder; Asaas still
/// asks for the customer's IP address, the one they agreed from.
fn token_charge(order: &Order, customer: &str, token: &str) -> Result<Value, String> {
    let ip = order.remote_ip.as_deref().map(str::trim).filter(|ip| !ip.is_empty());
    let Some(ip) = ip else {
        return Err("Asaas needs the customer's IP address to charge a card.".to_string());
    };
    let mut body = json!({
        "customer": customer,
        "billingType": "CREDIT_CARD",
        "dueDate": order.today,
        "description": format!("Pedido {}", order.order_number),
        "externalReference": order.order_number,
        "creditCardToken": token,
        "remoteIp": ip,
    });
    set_amount(&mut body, order);
    Ok(body)
}

fn billing_type(method: &str) -> Option<&'static str> {
    match method {
        "pix" => Some("PIX"),
        "boleto" => Some("BOLETO"),
        "credit_card" => Some("CREDIT_CARD"),
        _ => None,
    }
}

/// Days from 1970-01-01 to a civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `YYYY-MM-DD` plus some days, or `None` when the date does not parse.
fn add_days(date: &str, days: i64) -> Option<String> {
    let mut parts = date.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let (y, m, d) = civil_from_days(days_from_civil(y, m, d) + days);
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// Reais as the number Asaas expects, from cents, without going through a float division error.
fn reais(cents: i64) -> Value {
    let text = format!("{}.{:02}", cents / 100, cents % 100);
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// What to tell the owner for each answer of Asaas. The payer's data is never repeated.
fn explain(status: u16, body: &[u8], environment: &str) -> String {
    let details: Vec<String> = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("errors").and_then(Value::as_array).map(|list| {
                list.iter()
                    .filter_map(|e| e.get("description").and_then(Value::as_str))
                    .take(3)
                    .map(|d| d.chars().take(200).collect::<String>())
                    .collect()
            })
        })
        .unwrap_or_default();
    match status {
        401 => format!(
            "Asaas refused the API key. Check that it is correct and that it belongs to the {environment} environment."
        ),
        403 => "Asaas refused the request. Check the permissions of the API key.".to_string(),
        400 | 404 | 422 if !details.is_empty() => format!("Asaas rejected the request: {}", details.join(" ")),
        400 | 422 => "Asaas rejected the request.".to_string(),
        429 => "Asaas is limiting requests. Try again in a moment.".to_string(),
        500..=599 => "Asaas is unavailable right now. Try again later.".to_string(),
        other => format!("Asaas answered with HTTP {other}"),
    }
}

/// Same length of work whatever the first difference is, so the token is not guessed byte by byte.
fn same_token(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= (*a.get(i).unwrap_or(&0) ^ *b.get(i).unwrap_or(&0)) as usize;
    }
    diff == 0
}

/// What a notice means for the order, as the id the store knows it by and the action.
///
/// An installment plan is followed by the id of the plan (`payment.installment`), the same for each
/// of its charges, so the first confirmed installment pays the order and the later ones find it
/// paid and change nothing. A single charge is followed by its own id. A late or deleted installment
/// never cancels the order: the store releases an unpaid order by itself, and a paid one stays paid.
fn webhook_result(body: &Value) -> (String, &'static str) {
    let event = body["event"].as_str().unwrap_or_default();
    let payment = &body["payment"];
    let plan = payment["installment"].as_str().filter(|plan| !plan.is_empty());
    let id = plan.or_else(|| payment["id"].as_str()).unwrap_or_default();
    let action = if id.is_empty() { "ignore" } else { webhook_action(event) };
    let action = if plan.is_some() && action == "mark_canceled" { "ignore" } else { action };
    (id.to_string(), action)
}

fn webhook_action(event: &str) -> &'static str {
    match event {
        "PAYMENT_RECEIVED" | "PAYMENT_CONFIRMED" => "mark_paid",
        "PAYMENT_OVERDUE" | "PAYMENT_DELETED" => "mark_canceled",
        "PAYMENT_REFUNDED" => "refunded",
        "PAYMENT_CHARGEBACK_REQUESTED" => "chargeback_opened",
        _ => "ignore",
    }
}

// ---------- calls ----------

fn call(config: &Config, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let key = config.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
    let Some(key) = key else {
        return Err("The Asaas API key is not set.".to_string());
    };
    let environment = if base_url(config) == PRODUCTION { "production" } else { "sandbox" };
    let req = HttpRequest::new(format!("{}{path}", base_url(config)))
        .with_method(method)
        .with_header("access_token", key)
        .with_header("Content-Type", "application/json")
        .with_header("User-Agent", "OxidStore-Asaas-Plugin");
    let res = match http::request::<Vec<u8>>(&req, body.map(|b| b.to_string().into_bytes())) {
        Ok(res) => res,
        Err(_) => return Err("Could not reach Asaas. Check the store's network access.".to_string()),
    };
    if res.status_code() >= 300 {
        return Err(explain(res.status_code(), &res.body(), environment));
    }
    serde_json::from_slice(&res.body()).map_err(|_| "Asaas sent an answer that could not be read.".to_string())
}

/// The payer's customer in Asaas: the one with the same CPF or CNPJ, or a new one that Asaas will
/// not e-mail (the store talks to its customers).
fn customer_id(config: &Config, order: &Order) -> Result<String, String> {
    let document = order.customer_document.as_deref().unwrap_or_default();
    let found = call(config, "GET", &format!("/customers?cpfCnpj={document}&limit=1"), None)?;
    if let Some(id) = found["data"][0]["id"].as_str() {
        return Ok(id.to_string());
    }
    let created = call(
        config,
        "POST",
        "/customers",
        Some(json!({
            "name": order.customer_name,
            "cpfCnpj": document,
            "email": order.customer_email,
            "notificationDisabled": true,
        })),
    )?;
    created["id"].as_str().map(String::from).ok_or_else(|| "Asaas did not return the customer.".to_string())
}

fn create(input: &CreateInput) -> Result<Intent, String> {
    let order = &input.order;
    let config = &input.config;
    if order.currency != "BRL" {
        return Err("Asaas charges in BRL only.".to_string());
    }
    let method = order.payment_method.as_deref().unwrap_or("pix");
    let Some(billing) = billing_type(method) else {
        return Err(format!("Asaas does not offer the payment method '{method}'."));
    };
    let count = installment_count(order);
    if count > MAX_INSTALLMENTS {
        return Err(format!("Asaas takes at most {MAX_INSTALLMENTS} installments."));
    }
    if order.customer_document.as_deref().is_none_or(str::is_empty)
        || order.customer_name.as_deref().is_none_or(|n| n.trim().is_empty())
    {
        return Err("Asaas needs the payer's name and CPF or CNPJ.".to_string());
    }
    // Pix lasts until the end of the next day; boleto and card links give three days.
    let due = add_days(&order.today, if method == "pix" { 1 } else { 3 })
        .ok_or_else(|| "The store did not send a valid date.".to_string())?;

    let customer = customer_id(config, order)?;
    let token = order.card_token.as_deref().filter(|_| method == "credit_card");
    let with_card = method == "credit_card" && (order.card.is_some() || token.is_some());
    let body = if let Some(token) = token {
        token_charge(order, &customer, token)?
    } else if with_card {
        // A card charged right away is due today.
        card_charge(order, &customer, &order.today)?
    } else {
        let mut body = json!({
            "customer": customer,
            "billingType": billing,
            "dueDate": due,
            "description": format!("Pedido {}", order.order_number),
            "externalReference": order.order_number,
        });
        set_amount(&mut body, order);
        body
    };
    let payment = call(config, "POST", "/payments", Some(body))?;
    let id = payment["id"].as_str().ok_or_else(|| "Asaas did not return the charge.".to_string())?;

    // An installment plan is one order with several charges. The first one comes back with the id of
    // the plan; the store follows the plan, so every installment's notice finds the order.
    let plan = payment["installment"].as_str().filter(|plan| !plan.is_empty() && count > 1);
    let external_id = plan.unwrap_or(id);
    let mut payload = json!({
        "method": method,
        "provider": "asaas",
        "external_id": external_id,
        "amount_cents": order.total_cents,
        "due_date": due,
        // The Asaas page works for every method, so it is the way out when something below fails.
        "payment_url": payment["invoiceUrl"],
    });
    if count > 1 {
        payload["installments"] = json!(count);
        payload["first_payment_id"] = json!(id);
    }
    match method {
        "pix" => {
            match call(config, "GET", &format!("/payments/{id}/pixQrCode"), None) {
                Ok(qr) => {
                    payload["copy_paste"] = qr["payload"].clone();
                    payload["qr_code_text"] = qr["payload"].clone();
                    payload["qr_code_image"] = qr["encodedImage"].clone();
                    payload["expires_at"] = qr["expirationDate"].clone();
                }
                // The charge exists; say why the code is missing so the owner can fix the account.
                Err(message) => payload["notice"] = serde_json::Value::String(message),
            }
        }
        "boleto" => {
            payload["boleto_url"] = payment["bankSlipUrl"].clone();
            match call(config, "GET", &format!("/payments/{id}/identificationField"), None) {
                Ok(line) => payload["digitable_line"] = line["identificationField"].clone(),
                Err(message) => payload["notice"] = serde_json::Value::String(message),
            }
        }
        "credit_card" if with_card => {
            // Only what the customer can see on their own receipt; the token and the number stay out.
            payload["card_brand"] = payment["creditCard"]["creditCardBrand"].clone();
            payload["card_last_digits"] = payment["creditCard"]["creditCardNumber"].clone();
            payload["payment_url"] = Value::Null;
        }
        _ => {}
    }
    // Only returned when tokenization is enabled on the Asaas account.
    let card_token = payment["creditCard"]["creditCardToken"]
        .as_str()
        .filter(|_| order.save_card && with_card)
        .map(String::from);
    Ok(Intent { external_id: external_id.to_string(), status: "pending_payment".to_string(), payload, card_token })
}

#[plugin_fn]
pub fn create_payment(Json(input): Json<CreateInput>) -> FnResult<Json<Intent>> {
    match create(&input) {
        Ok(intent) => Ok(Json(intent)),
        Err(message) => Err(WithReturnCode::new(Error::msg(message), 1)),
    }
}

#[derive(Deserialize)]
struct WebhookInput {
    #[serde(default)]
    headers: std::collections::HashMap<String, String>,
    body: String,
    #[serde(default)]
    config: Config,
}

#[derive(Serialize)]
struct WebhookOutput {
    external_id: String,
    action: &'static str,
}

#[plugin_fn]
pub fn handle_webhook(Json(input): Json<WebhookInput>) -> FnResult<Json<WebhookOutput>> {
    let expected = input.config.webhook_token.as_deref().map(str::trim).unwrap_or_default();
    let sent = input.headers.get("asaas-access-token").map(|t| t.trim()).unwrap_or_default();
    if expected.is_empty() || !same_token(expected, sent) {
        return Err(WithReturnCode::new(Error::msg("The webhook token does not match."), 1));
    }
    let body: Value = serde_json::from_str(&input.body)
        .map_err(|_| WithReturnCode::new(Error::msg("The webhook body is not JSON."), 1))?;
    let (external_id, action) = webhook_result(&body);
    Ok(Json(WebhookOutput { external_id, action }))
}

#[derive(Deserialize)]
struct RefundInput {
    refund_id: String,
    payment_external_id: String,
    order_number: String,
    amount_cents: i64,
    /// More than one: the order was paid in card installments and `payment_external_id` is the plan.
    #[serde(default)]
    installments: Option<u8>,
    #[serde(default)]
    config: Config,
}

#[derive(Serialize)]
struct RefundOutput {
    status: &'static str,
    external_id: Option<String>,
    error: Option<String>,
}

/// An installment plan is refunded through the plan (`/installments/{id}/refund`, which takes a
/// partial `value`); a single charge through the charge.
fn refund_request(input: &RefundInput) -> (String, Value) {
    let plan = input.installments.unwrap_or(1) > 1;
    let path = if plan {
        format!("/installments/{}/refund", input.payment_external_id)
    } else {
        format!("/payments/{}/refund", input.payment_external_id)
    };
    let body = json!({
        "value": reais(input.amount_cents),
        "description": format!("Estorno do pedido {}", input.order_number),
    });
    (path, body)
}

#[plugin_fn]
pub fn refund_payment(Json(input): Json<RefundInput>) -> FnResult<Json<RefundOutput>> {
    let _ = &input.refund_id;
    let (path, body) = refund_request(&input);
    let result = call(&input.config, "POST", &path, Some(body));
    Ok(Json(match result {
        Ok(payment) => {
            let status = payment["status"].as_str().unwrap_or_default();
            RefundOutput {
                status: if status.contains("REQUESTED") || status.contains("IN_PROGRESS") { "pending" } else { "completed" },
                external_id: payment["id"].as_str().map(String::from),
                error: None,
            }
        }
        Err(message) => RefundOutput { status: "failed", external_id: None, error: Some(message) },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_is_sandbox_unless_production_is_chosen() {
        let c = |e: Option<&str>| Config { environment: e.map(String::from), ..Config::default() };
        assert_eq!(base_url(&c(Some("production"))), PRODUCTION);
        assert_eq!(base_url(&c(Some("sandbox"))), SANDBOX);
        assert_eq!(base_url(&c(Some("prod"))), SANDBOX);
        assert_eq!(base_url(&c(None)), SANDBOX);
    }

    #[test]
    fn dates_add_days_across_months_years_and_leap_days() {
        assert_eq!(add_days("2026-12-08", 1).as_deref(), Some("2026-12-09"));
        assert_eq!(add_days("2026-12-30", 3).as_deref(), Some("2027-01-02"));
        assert_eq!(add_days("2028-02-27", 3).as_deref(), Some("2028-03-01"));
        assert_eq!(add_days("2027-02-27", 3).as_deref(), Some("2027-03-02"));
        assert!(add_days("nope", 1).is_none());
        assert!(add_days("2026-13-01", 1).is_none());
    }

    #[test]
    fn money_goes_to_asaas_as_reais_with_two_decimals() {
        assert_eq!(reais(12990).to_string(), "129.9");
        assert_eq!(reais(5).to_string(), "0.05");
        assert_eq!(reais(10000).to_string(), "100.0");
        assert_eq!(reais(8990).as_f64(), Some(89.9));
    }

    #[test]
    fn methods_map_to_asaas_billing_types() {
        assert_eq!(billing_type("pix"), Some("PIX"));
        assert_eq!(billing_type("boleto"), Some("BOLETO"));
        assert_eq!(billing_type("credit_card"), Some("CREDIT_CARD"));
        assert_eq!(billing_type("cash"), None);
    }

    #[test]
    fn only_the_right_token_passes() {
        assert!(same_token("a-long-secret", "a-long-secret"));
        assert!(!same_token("a-long-secret", "a-long-secreT"));
        assert!(!same_token("a-long-secret", "a-long-secre"));
        assert!(!same_token("a-long-secret", ""));
    }

    #[test]
    fn events_become_actions() {
        assert_eq!(webhook_action("PAYMENT_RECEIVED"), "mark_paid");
        assert_eq!(webhook_action("PAYMENT_CONFIRMED"), "mark_paid");
        assert_eq!(webhook_action("PAYMENT_OVERDUE"), "mark_canceled");
        assert_eq!(webhook_action("PAYMENT_REFUNDED"), "refunded");
        assert_eq!(webhook_action("PAYMENT_CHARGEBACK_REQUESTED"), "chargeback_opened");
        // The dispute going on, or won and waiting for the reversal, is for the owner to close.
        assert_eq!(webhook_action("PAYMENT_CHARGEBACK_DISPUTE"), "ignore");
        assert_eq!(webhook_action("PAYMENT_CREATED"), "ignore");
    }

    #[test]
    fn errors_are_clear_and_keep_the_payer_out() {
        assert!(explain(401, b"{}", "sandbox").contains("sandbox"));
        let body = br#"{"errors":[{"code":"invalid_cpfCnpj","description":"O CPF/CNPJ informado e invalido."}]}"#;
        assert!(explain(400, body, "production").contains("CPF/CNPJ"));
        assert!(explain(503, b"", "production").contains("unavailable"));
        assert!(!explain(500, b"12345678909", "production").contains("12345678909"));
    }
}

#[test]
fn a_card_charge_carries_the_card_the_holder_and_the_customers_ip() {
    let order = Order {
        order_number: "OX-1".into(),
        total_cents: 14990,
        installments: None,
        currency: "BRL".into(),
        customer_email: Some("ana@example.com".into()),
        customer_name: Some("Ana Souza".into()),
        customer_document: Some("52998224725".into()),
        payment_method: Some("credit_card".into()),
        today: "2026-12-09".into(),
        card: Some(Card {
            holder_name: "ANA SOUZA".into(),
            number: "4111111111111111".into(),
            expiry_month: "07".into(),
            expiry_year: "2029".into(),
            cvv: "123".into(),
        }),
        remote_ip: Some("203.0.113.9".into()),
        payer_address: Some(PayerAddress {
            zip: Some("01310-100".into()),
            number: Some("1000".into()),
            phone: Some("(11) 91234-5678".into()),
        }),
        save_card: false,
        card_token: None,
    };
    let renewal = token_charge(&order, "cus_1", "tok_1").unwrap();
    assert_eq!(renewal["creditCardToken"], "tok_1");
    assert_eq!(renewal["remoteIp"], "203.0.113.9");
    assert!(renewal.get("creditCard").is_none());
    let body = card_charge(&order, "cus_1", "2026-12-09").unwrap();
    assert_eq!(body["billingType"], "CREDIT_CARD");
    assert_eq!(body["remoteIp"], "203.0.113.9");
    assert_eq!(body["creditCard"]["ccv"], "123");
    assert_eq!(body["creditCardHolderInfo"]["postalCode"], "01310100");
    assert_eq!(body["creditCardHolderInfo"]["phone"], "11912345678");

    // Without the address Asaas would refuse the charge: say so before calling it.
    let mut missing = order;
    missing.payer_address = Some(PayerAddress::default());
    assert!(card_charge(&missing, "cus_1", "2026-12-09").is_err());
    missing.payer_address = None;
    assert!(card_charge(&missing, "cus_1", "2026-12-09").is_err());
}


#[cfg(test)]
mod installment_tests {
    use super::*;

    fn order(method: &str, installments: Option<u8>) -> Order {
        Order {
            order_number: "OX-2".into(),
            total_cents: 10001,
            installments,
            currency: "BRL".into(),
            customer_email: None,
            customer_name: Some("Ana".into()),
            customer_document: Some("52998224725".into()),
            payment_method: Some(method.into()),
            today: "2026-12-09".into(),
            card: Some(Card {
                holder_name: "ANA".into(),
                number: "4111111111111111".into(),
                expiry_month: "07".into(),
                expiry_year: "2029".into(),
                cvv: "123".into(),
            }),
            remote_ip: Some("203.0.113.9".into()),
            payer_address: Some(PayerAddress {
                zip: Some("01310100".into()),
                number: Some("10".into()),
                phone: None,
            }),
            save_card: false,
            card_token: None,
        }
    }

    #[test]
    fn one_payment_sends_only_value() {
        for n in [None, Some(1), Some(0)] {
            let body = card_charge(&order("credit_card", n), "cus_1", "2026-12-09").unwrap();
            assert_eq!(body["value"].as_f64(), Some(100.01));
            assert!(body.get("installmentCount").is_none());
            assert!(body.get("totalValue").is_none());
            assert!(body.get("installmentValue").is_none());
        }
    }

    #[test]
    fn installments_send_the_count_and_the_total_never_both_values() {
        let body = card_charge(&order("credit_card", Some(6)), "cus_1", "2026-12-09").unwrap();
        assert_eq!(body["installmentCount"], 6);
        assert_eq!(body["totalValue"].as_f64(), Some(100.01));
        assert!(body.get("value").is_none());
        assert!(body.get("installmentValue").is_none());
        // the card is still in the body, only for Asaas
        assert_eq!(body["creditCard"]["ccv"], "123");
    }

    #[test]
    fn installments_only_count_for_a_card() {
        assert_eq!(installment_count(&order("pix", Some(6))), 1);
        assert_eq!(installment_count(&order("boleto", Some(3))), 1);
        assert_eq!(installment_count(&order("credit_card", Some(3))), 3);
        let mut body = json!({});
        set_amount(&mut body, &order("pix", Some(6)));
        assert!(body.get("installmentCount").is_none());
        assert!(body.get("value").is_some());
    }

    #[test]
    fn every_installment_of_a_plan_maps_to_the_plan() {
        let first = json!({"event": "PAYMENT_CONFIRMED", "payment": {"id": "pay_1", "installment": "ins_9"}});
        let later = json!({"event": "PAYMENT_RECEIVED", "payment": {"id": "pay_2", "installment": "ins_9"}});
        assert_eq!(webhook_result(&first), ("ins_9".to_string(), "mark_paid"));
        assert_eq!(webhook_result(&later), ("ins_9".to_string(), "mark_paid"));
    }

    #[test]
    fn a_single_charge_maps_to_its_own_id_and_null_installment_is_none() {
        let single = json!({"event": "PAYMENT_CONFIRMED", "payment": {"id": "pay_1", "installment": null}});
        assert_eq!(webhook_result(&single), ("pay_1".to_string(), "mark_paid"));
        let overdue = json!({"event": "PAYMENT_OVERDUE", "payment": {"id": "pay_1"}});
        assert_eq!(webhook_result(&overdue), ("pay_1".to_string(), "mark_canceled"));
        let nothing = json!({"event": "PAYMENT_CONFIRMED", "payment": {}});
        assert_eq!(webhook_result(&nothing).1, "ignore");
    }

    #[test]
    fn a_late_installment_never_cancels_the_order() {
        for event in ["PAYMENT_OVERDUE", "PAYMENT_DELETED"] {
            let body = json!({"event": event, "payment": {"id": "pay_2", "installment": "ins_9"}});
            assert_eq!(webhook_result(&body), ("ins_9".to_string(), "ignore"));
        }
        let refunded = json!({"event": "PAYMENT_REFUNDED", "payment": {"id": "pay_2", "installment": "ins_9"}});
        assert_eq!(webhook_result(&refunded).1, "refunded");
    }

    #[test]
    fn a_plan_is_refunded_through_the_plan() {
        let input = |installments| RefundInput {
            refund_id: "r".into(),
            payment_external_id: "ins_9".into(),
            order_number: "OX-2".into(),
            amount_cents: 5000,
            installments,
            config: Config::default(),
        };
        assert_eq!(refund_request(&input(Some(6))).0, "/installments/ins_9/refund");
        assert_eq!(refund_request(&input(None)).0, "/payments/ins_9/refund");
        assert_eq!(refund_request(&input(Some(1))).0, "/payments/ins_9/refund");
        assert_eq!(refund_request(&input(Some(6))).1["value"].as_f64(), Some(50.0));
    }
}
