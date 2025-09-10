use anyhow::Result;
use sui_sdk::SuiClientBuilder;
use sui_types::{
    base_types::SuiAddress,
    programmable_transaction_builder::ProgrammableTransactionBuilder,
    transaction::{TransactionData, Transaction},
    crypto::{SuiKeyPair, Signature},
};
use shared_crypto::intent::{Intent, IntentMessage};
use sui_types::quorum_driver_types::ExecuteTransactionRequestType;
use sui_json_rpc_types::{SuiTransactionBlockResponseOptions, SuiTransactionBlockEffectsAPI};
use tracing::{info, error};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    dotenv::dotenv().ok();
    
    info!("🧪 Starting simple transaction test...");
    
    // Sui 클라이언트 연결
    let sui_client = SuiClientBuilder::default()
        .build("https://fullnode.testnet.sui.io:443")
        .await?;
    
    info!("✅ Connected to Sui Testnet");
    
    // 개인키 로드
    let private_key_hex = std::env::var("MEV_PRIVATE_KEY")
        .map_err(|_| anyhow::anyhow!("MEV_PRIVATE_KEY environment variable must be set"))?;
    let keypair = SuiKeyPair::decode(&private_key_hex)
        .map_err(|e| anyhow::anyhow!("Failed to decode private key: {}", e))?;
    let sender = SuiAddress::from(&keypair.public());
    
    info!("📍 Sender address: {}", sender);
    
    // 사용자의 SUI 코인 찾기
    let coins = sui_client
        .coin_read_api()
        .get_coins(sender, Some("0x2::sui::SUI".to_string()), None, None)
        .await?;
    
    if coins.data.is_empty() {
        return Err(anyhow::anyhow!("No SUI coins found"));
    }
    
    let gas_coin = &coins.data[0];
    let gas_obj = gas_coin.coin_object_id;
    let gas_balance = gas_coin.balance;
    
    info!("⛽ Gas coin: {} (Balance: {} MIST)", gas_obj, gas_balance);
    
    // 가스 오브젝트 상세 정보 가져오기
    let obj_response = sui_client
        .read_api()
        .get_object_with_options(
            gas_obj,
            sui_json_rpc_types::SuiObjectDataOptions::full_content(),
        )
        .await?;
    
    let obj_data = obj_response.data
        .ok_or_else(|| anyhow::anyhow!("Gas object not found"))?;
    
    let gas_version = obj_data.version;
    let gas_digest = obj_data.digest;
    
    info!("📋 Gas object details:");
    info!("   - Version: {}", gas_version);
    info!("   - Digest: {}", gas_digest);
    info!("   - Owner: {:?}", obj_data.owner);
    
    // 매우 간단한 트랜잭션 생성 (아무것도 하지 않는 빈 트랜잭션)
    let pt_builder = ProgrammableTransactionBuilder::new();
    let pt = pt_builder.finish();
    
    info!("🔨 Creating simple empty transaction...");
    
    let gas_price = 1000; // 기준 가스 가격 (RGP)
    let gas_budget = 100_000_000; // 낮은 가스 예산 (1억 MIST)
    
    let tx_data = TransactionData::new_programmable(
        sender,
        vec![(gas_obj, gas_version, gas_digest)],
        pt,
        gas_budget, // 가스 예산이 먼저
        gas_price,  // 가스 가격이 나중
    );
    
    info!("✅ Transaction data created");
    info!("   - Gas price: {}", gas_price);
    info!("   - Gas budget: {}", gas_budget);
    
    // Intent 기반 서명
    let intent = Intent::sui_transaction();
    let intent_msg = IntentMessage::new(intent, tx_data.clone());
    let signature = Signature::new_secure(&intent_msg, &keypair);
    let transaction = Transaction::from_data(tx_data, vec![signature]);
    
    info!("✅ Transaction signed");
    
    // 트랜잭션 실행
    info!("🚀 Executing simple transaction...");
    let start_time = std::time::Instant::now();
    
    match sui_client
        .quorum_driver_api()
        .execute_transaction_block(
            transaction,
            SuiTransactionBlockResponseOptions::full_content(),
            Some(ExecuteTransactionRequestType::WaitForLocalExecution),
        )
        .await
    {
        Ok(response) => {
            let elapsed = start_time.elapsed();
            info!("🎉 SUCCESS! Transaction completed in {:?}", elapsed);
            info!("📋 Transaction digest: {}", response.digest);
            
            if let Some(effects) = &response.effects {
                info!("📊 Transaction effects: {:?}", effects.status());
            }
        }
        Err(e) => {
            let elapsed = start_time.elapsed();
            error!("❌ FAILED after {:?}: {}", elapsed, e);
            error!("🔍 Error details: {:?}", e);
            
            if e.to_string().contains("504") {
                error!("🚨 504 Gateway Timeout - Network or RPC issue");
            }
            
            return Err(e.into());
        }
    }
    
    info!("✅ Simple transaction test completed successfully!");
    Ok(())
}
