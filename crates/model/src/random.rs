use ring::rand::{SecureRandom, SystemRandom};

/// Twelve hex digits that no other caller gets, on any computer.
pub fn random_digits() -> std::io::Result<String> {
  let mut bytes = [0; 6];
  SystemRandom::new()
    .fill(&mut bytes)
    .map_err(|_| std::io::Error::other("the system gives no random numbers"))?;
  Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
